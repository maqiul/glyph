use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    Context, CursorStyle, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render,
    RenderImage, Styled, Window, div, prelude::*, px,
};
use gpui_widgets::{
    Button, Checkbox, ImageView, Slider, Switch, TextInput, ToastItem, ToastStack, theme,
};

use crate::{common, style};
use glyph_core::Settings;
use glyph_core::i18n::tr;
use glyph_services::error::GlyphError;
use glyph_services::watermark::{self, WmPos};

const FORMATS: [&str; 3] = ["png", "jpg", "webp"];

pub struct ImageTool {
    settings: Entity<Settings>,
    path: Option<PathBuf>,
    pixels: Option<Arc<image::RgbaImage>>,
    image: Option<Arc<RenderImage>>,
    original: Option<Arc<RenderImage>>,
    original_size: (u32, u32),
    width: Entity<TextInput>,
    height: Entity<TextInput>,
    fmt: usize,
    quality: u8,
    lock_aspect: bool,
    grayscale: bool,
    rotation: u32,
    wm_on: bool,
    wm_text: Entity<TextInput>,
    wm_size: u32,
    wm_opacity: u8,
    wm_pos: usize,
    open_select: Option<&'static str>,
    focus_handle: FocusHandle,
    loading: bool,
    /// 预览任务跑在后台，期间又改了参数时记下来，任务结束后再补算一次
    stale: bool,
    error: Option<String>,
    info: Option<String>,
    status: Option<String>,
    toasts: common::TimedToasts,
}

impl ImageTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let entity = cx.entity();
        let language = settings.read(cx).language;
        let width = cx.new(|cx| {
            let entity = entity.clone();
            TextInput::new(cx)
                .placeholder(tr(language, "image.width"))
                .on_change(move |text, _, cx| {
                    let text = text.to_string();
                    entity.update(cx, |this, cx| this.on_width_change(text, cx));
                })
        });
        let height = cx.new(|cx| {
            let entity = entity.clone();
            TextInput::new(cx)
                .placeholder(tr(language, "image.height"))
                .on_change(move |text, _, cx| {
                    let text = text.to_string();
                    entity.update(cx, |this, cx| this.on_height_change(text, cx));
                })
        });
        let wm_text = cx.new(|cx| {
            let entity = entity.clone();
            TextInput::new(cx)
                .placeholder(tr(language, "image.wmTextPh"))
                .on_change(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.schedule_preview(cx));
                })
        });
        Self {
            settings,
            path: None,
            pixels: None,
            image: None,
            original: None,
            original_size: (0, 0),
            width,
            height,
            fmt: 0,
            quality: 85,
            lock_aspect: true,
            grayscale: false,
            rotation: 0,
            wm_on: false,
            wm_text,
            wm_size: 24,
            wm_opacity: 50,
            wm_pos: 0,
            open_select: None,
            focus_handle: cx.focus_handle(),
            loading: false,
            stale: false,
            error: None,
            info: None,
            status: None,
            toasts: common::TimedToasts::new(),
        }
    }

    fn on_width_change(&mut self, text: String, cx: &mut Context<Self>) {
        let Ok(width) = text.parse::<u32>() else {
            return;
        };
        if !self.lock_aspect || self.original_size.0 == 0 || self.original_size.1 == 0 {
            return;
        }
        let (mut original_width, mut original_height) = self.original_size;
        if self.rotation % 2 == 1 {
            std::mem::swap(&mut original_width, &mut original_height);
        }
        let height =
            ((width as f64 * original_height as f64 / original_width as f64).round() as u32).max(1);
        self.height.update(cx, |input, cx| {
            input.set_text_silent(height.to_string(), cx)
        });
        self.schedule_preview(cx);
    }

    fn on_height_change(&mut self, text: String, cx: &mut Context<Self>) {
        let Ok(height) = text.parse::<u32>() else {
            return;
        };
        if !self.lock_aspect || self.original_size.0 == 0 || self.original_size.1 == 0 {
            return;
        }
        let (mut original_width, mut original_height) = self.original_size;
        if self.rotation % 2 == 1 {
            std::mem::swap(&mut original_width, &mut original_height);
        }
        let width = ((height as f64 * original_width as f64 / original_height as f64).round()
            as u32)
            .max(1);
        self.width
            .update(cx, |input, cx| input.set_text_silent(width.to_string(), cx));
        self.schedule_preview(cx);
    }

    /// 原版把整块 `.dev-drop` 当按钮用，没有独立的「选择文件」控件
    fn pick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg", "webp", "bmp", "gif"])
                        .pick_file()
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(path) = picked {
                    this.select_path(path, cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn select_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = None;
        self.pixels = None;
        self.image = None;
        self.original = None;
        self.original_size = (0, 0);
        self.loading = true;
        self.error = None;
        self.info = None;
        self.status = None;
        let read_path = path.clone();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = std::fs::read(&read_path).map_err(GlyphError::from)?;
                    let size = bytes.len();
                    let pixels = image::load_from_memory(&bytes)
                        .map_err(|error| GlyphError::Internal(format!("decode: {error}")))?
                        .to_rgba8();
                    let (width, height) = (pixels.width(), pixels.height());
                    Ok::<_, GlyphError>((Arc::new(pixels), width, height, size))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((pixels, width, height, bytes)) => {
                        this.path = Some(path);
                        this.original_size = (width, height);
                        this.width
                            .update(cx, |input, cx| input.set_text_silent(width.to_string(), cx));
                        this.height.update(cx, |input, cx| {
                            input.set_text_silent(height.to_string(), cx)
                        });
                        this.info = Some(format!(
                            "{width}×{height} · {}",
                            common::format_bytes(bytes)
                        ));
                        this.rotation = 0;
                        this.grayscale = false;
                        this.quality = 85;
                        this.wm_on = false;
                        this.wm_size = 24;
                        this.wm_opacity = 50;
                        this.wm_pos = 0;
                        this.wm_text
                            .update(cx, |input, cx| input.set_text_silent("", cx));
                        this.pixels = Some(pixels);
                        this.refresh_preview(cx);
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        common::push_toast(this, cx, ToastItem::new(error.to_string()).danger());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// 原版 `.dev-drop-hint`：`文件名 · 原尺寸 · → 目标尺寸 · 输出体积`
    fn set_hint(&mut self, target: (u32, u32), bytes: usize) {
        let (w, h) = self.original_size;
        let name = self
            .path
            .as_ref()
            .map(|path| common::file_name(path))
            .unwrap_or_default();
        self.info = Some(format!(
            "{name} · {w}×{h} · → {}×{} · {}",
            target.0,
            target.1,
            common::format_bytes(bytes)
        ));
    }

    /// 当前所有变换参数，预览与保存共用一条管线
    fn pipeline(&self, cx: &gpui::App) -> Pipeline {
        Pipeline {
            width: self.width.read(cx).text().parse::<u32>().ok(),
            height: self.height.read(cx).text().parse::<u32>().ok(),
            rotation: self.rotation,
            grayscale: self.grayscale,
            fmt: self.fmt,
            quality: self.quality,
            source_h: self.original_size.1,
            wm: WmParams {
                on: self.wm_on,
                text: self.wm_text.read(cx).text().to_string(),
                size: self.wm_size,
                opacity: self.wm_opacity,
                pos: self.wm_pos,
            },
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.image = self.original.clone();
        self.grayscale = false;
        self.rotation = 0;
        self.quality = 85;
        self.wm_on = false;
        self.wm_size = 24;
        self.wm_opacity = 50;
        self.wm_pos = 0;
        self.wm_text
            .update(cx, |input, cx| input.set_text_silent("", cx));
        self.status = None;
        let (width, height) = self.original_size;
        self.width
            .update(cx, |input, cx| input.set_text_silent(width.to_string(), cx));
        self.height.update(cx, |input, cx| {
            input.set_text_silent(height.to_string(), cx)
        });
        self.info = if width == 0 {
            None
        } else {
            Some(format!("{width}×{height}"))
        };
        self.error = None;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// 文本框回调触发时 `TextInput` 自身还在被借用，直接读它的内容会重入。
    /// 推迟一轮，等输入更新结束后再取值重算。
    fn schedule_preview(&mut self, cx: &mut Context<Self>) {
        if self.pixels.is_none() {
            return;
        }
        let entity = cx.entity();
        cx.defer(move |cx| {
            entity.update(cx, |this, cx| this.refresh_preview(cx));
        });
    }

    /// 参数一变就重算，和原版的实时预览一致
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        if self.pixels.is_none() {
            return;
        }
        if self.loading {
            self.stale = true;
            return;
        }
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        let pipeline = self.pipeline(cx);
        let source = self.original_size;
        self.loading = true;
        self.error = None;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let image = render_pixels(&pixels, &pipeline)?;
                    let size = (image.width(), image.height());
                    let bytes =
                        encode_image(image.clone(), image_format(pipeline.fmt), pipeline.quality)?
                            .len();
                    Ok::<_, GlyphError>((image, size, bytes))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((image, size, bytes)) => {
                        let render = common::render_image(image);
                        if this.original.is_none() {
                            this.original = Some(render.clone());
                        }
                        this.image = Some(render);
                        this.set_hint(size, bytes);
                    }
                    Err(error) => {
                        this.error = Some(error.to_string());
                        this.info = Some(format!("{}×{}", source.0, source.1));
                        common::push_toast(this, cx, ToastItem::new(error.to_string()).danger());
                    }
                }
                if std::mem::take(&mut this.stale) {
                    this.refresh_preview(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn transform_and_save(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(pixels) = self.pixels.clone() else {
            return;
        };
        let pipeline = self.pipeline(cx);
        let default_name = format!(
            "{}.{}",
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("image"),
            FORMATS[self.fmt]
        );
        self.loading = true;
        self.error = None;
        self.status = None;
        cx.spawn(async move |entity, cx| {
            let output = cx
                .background_executor()
                .spawn(async move {
                    let image = render_pixels(&pixels, &pipeline)?;
                    let output = rfd::FileDialog::new()
                        .add_filter("Image", &["png", "jpg", "jpeg", "webp"])
                        .set_file_name(&default_name)
                        .save_file();
                    let Some(output) = output else {
                        return Ok::<Option<(PathBuf, usize)>, GlyphError>(None);
                    };
                    let bytes = encode_image(image, image_format(pipeline.fmt), pipeline.quality)?;
                    std::fs::write(&output, &bytes).map_err(GlyphError::from)?;
                    Ok(Some((output, bytes.len())))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match output {
                    Ok(Some((path, bytes))) => {
                        let language = this.settings.read(cx).language;
                        this.status = Some(if matches!(language, glyph_core::Language::Zh) {
                            format!(
                                "{}：{}（{}）",
                                tr(language, "image.saved"),
                                path.display(),
                                common::format_bytes(bytes)
                            )
                        } else {
                            format!(
                                "{}: {} ({})",
                                tr(language, "image.saved"),
                                path.display(),
                                common::format_bytes(bytes)
                            )
                        });
                        common::push_toast(
                            this,
                            cx,
                            ToastItem::new(tr(language, "common.success")).success(),
                        );
                    }
                    Ok(None) => {}
                    Err(error) => {
                        this.error = Some(error.to_string());
                        common::push_toast(this, cx, ToastItem::new(error.to_string()).danger());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// 水印参数，对应原版 ImageTool 的 wm* 状态
struct WmParams {
    on: bool,
    text: String,
    size: u32,
    opacity: u8,
    pos: usize,
}

/// 预览与保存共用的一套变换参数
struct Pipeline {
    width: Option<u32>,
    height: Option<u32>,
    rotation: u32,
    grayscale: bool,
    fmt: usize,
    quality: u8,
    source_h: u32,
    wm: WmParams,
}

/// 先做几何变换再叠水印，和原版 canvas 的 drawImage → fillText 顺序一致
fn render_pixels(pixels: &image::RgbaImage, p: &Pipeline) -> Result<image::RgbaImage, GlyphError> {
    let mut image = transform_pixels(pixels, p.width, p.height, p.rotation, p.grayscale)?;
    if p.wm.on && !p.wm.text.is_empty() {
        watermark::draw(
            &mut image,
            &p.wm.text,
            p.wm.size,
            p.source_h,
            p.wm.opacity,
            WmPos::from_index(p.wm.pos),
        )?;
    }
    Ok(image)
}

fn image_format(index: usize) -> image::ImageFormat {
    match index {
        1 => image::ImageFormat::Jpeg,
        2 => image::ImageFormat::WebP,
        _ => image::ImageFormat::Png,
    }
}

fn transform_pixels(
    pixels: &image::RgbaImage,
    width: Option<u32>,
    height: Option<u32>,
    rotation: u32,
    grayscale: bool,
) -> Result<image::RgbaImage, GlyphError> {
    let mut image = pixels.clone();
    for _ in 0..rotation {
        image = image::imageops::rotate90(&image);
    }
    if grayscale {
        image = image::DynamicImage::ImageRgba8(image)
            .grayscale()
            .to_rgba8();
    }
    // 只填了一边时按原比例补另一边，和原版一样支持单边缩放
    let target = match (width.filter(|v| *v > 0), height.filter(|v| *v > 0)) {
        (Some(width), Some(height)) => Some((width, height)),
        (Some(width), None) if image.height() > 0 && image.width() > 0 => Some((
            width,
            ((width as f64 * image.height() as f64 / image.width() as f64).round() as u32).max(1),
        )),
        (None, Some(height)) if image.width() > 0 && image.height() > 0 => Some((
            ((height as f64 * image.width() as f64 / image.height() as f64).round() as u32).max(1),
            height,
        )),
        _ => None,
    };
    if let Some((width, height)) = target {
        image =
            image::imageops::resize(&image, width, height, image::imageops::FilterType::Lanczos3);
    }
    Ok(image)
}

/// JPEG 没有 alpha 通道：image 0.25 收到 Rgba8 会直接报错，
/// 所以按原版的白底铺平再编码
fn flatten_to_rgb(image: &image::RgbaImage) -> image::RgbImage {
    let mut base =
        image::RgbImage::from_pixel(image.width(), image.height(), image::Rgb([255, 255, 255]));
    for (x, y, pixel) in image.enumerate_pixels() {
        let alpha = pixel.0[3] as u32;
        let mut rgb = [0u8; 3];
        for (channel, out) in pixel.0[..3].iter().zip(rgb.iter_mut()) {
            *out = ((255 * (255 - alpha) + (*channel as u32) * alpha) / 255) as u8;
        }
        base.put_pixel(x, y, image::Rgb(rgb));
    }
    base
}

fn quantize_rgba(mut image: image::RgbaImage, quality: u8) -> image::RgbaImage {
    let quality = quality.clamp(1, 100);
    if quality >= 100 {
        return image;
    }
    let step = 1 + ((100 - quality) as u32 * 15 / 70);
    let quantize = |value: u8| -> u8 { (((value as u32 + step / 2) / step) * step).min(255) as u8 };
    for pixel in image.pixels_mut() {
        pixel.0[0] = quantize(pixel.0[0]);
        pixel.0[1] = quantize(pixel.0[1]);
        pixel.0[2] = quantize(pixel.0[2]);
    }
    image
}

fn encode_image(
    image: image::RgbaImage,
    format: image::ImageFormat,
    quality: u8,
) -> Result<Vec<u8>, GlyphError> {
    let mut bytes = Vec::new();
    if format == image::ImageFormat::Jpeg {
        let base = flatten_to_rgb(&image);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality);
        encoder
            .encode(
                &base,
                base.width(),
                base.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| GlyphError::Internal(format!("JPEG encode: {error}")))?;
    } else if format == image::ImageFormat::WebP {
        // image 0.25 只带无损 WebP 编码器：按质量做颜色量化近似有损效果，质量滑杆仍有实际影响
        let image = quantize_rgba(image, quality);
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), format)
            .map_err(|error| GlyphError::Internal(format!("encode: {error}")))?;
    } else {
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut std::io::Cursor::new(&mut bytes), format)
            .map_err(|error| GlyphError::Internal(format!("encode: {error}")))?;
    }
    Ok(bytes)
}

impl Focusable for ImageTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl common::DropdownHost for ImageTool {
    fn set_open_select(&mut self, id: Option<&'static str>) {
        self.open_select = id;
    }
}

/// 原版 `.image-field`：12px 灰字标签 + 控件，最小 120px 宽
fn image_field(label: impl Into<gpui::SharedString>, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w(px(120.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme::text_secondary())
                .child(label.into()),
        )
        .child(control)
}

impl Render for ImageTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        // 原版 `.image-body{flex:1;overflow:auto;padding:16px 20px;gap:14px}`，纯纵向堆叠
        let mut body = div()
            .id("image-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(20.))
            .py(px(16.))
            .overflow_y_scroll();
        // 原版 `.dev-drop`：1.5px 虚线圆角框，居中放预览图和一行摘要，整块可点。
        // gpui 无虚线描边，退化为 1px 实线。
        let preview = self.image.clone();
        let summary = self.info.clone();
        let drop = div()
            .id("image-drop")
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .min_h(px(160.))
            .border_1()
            .border_color(theme::border())
            .rounded(px(10.))
            .p(px(20.))
            .cursor(CursorStyle::PointingHand)
            .hover(|drop| drop.border_color(style::accent_fg()))
            .child(match preview {
                Some(image) => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        ImageView::from_render(image)
                            .fit_contain()
                            .w_full()
                            .h(px(300.)),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(theme::text_secondary())
                            .text_center()
                            .child(summary.unwrap_or_default()),
                    )
                    .into_any_element(),
                None => div()
                    .text_size(px(13.))
                    .text_color(theme::text_secondary())
                    .text_center()
                    .child(tr(language, "image.dropHint"))
                    .into_any_element(),
            })
            .on_click(cx.listener(|this, _, _, cx| this.pick(cx)));
        body = body.child(drop);
        if let Some(error) = &self.error {
            // 原版 `.image-err`：13px 红字，不是横幅
            body = body.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .text_color(theme::danger())
                    .child(format!("⚠ {error}")),
            );
        }
        if self.pixels.is_some() {
            let quality = self.quality;
            let lossy = matches!(self.fmt, 1 | 2);
            // 原版 `.image-grid{display:flex;flex-wrap:wrap;gap:12px 16px;align-items:flex-end}`
            body = body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_x(px(16.))
                    .gap_y(px(12.))
                    .child(image_field(
                        tr(language, "image.format"),
                        common::dropdown(
                            "image-fmt",
                            ["PNG", "JPEG", "WebP"],
                            self.fmt,
                            self.open_select == Some("image-fmt"),
                            cx,
                            |this, index, cx| {
                                this.fmt = index;
                                this.refresh_preview(cx);
                            },
                        ),
                    ))
                    .child(image_field(
                        format!("{} · {quality}%", tr(language, "image.quality")),
                        // Slider 自身是 w_full，但父级得是 flex 容器才会把宽度传下去
                        div().flex().w(px(160.)).child(
                            Slider::new("image-quality", quality as f32)
                                .range(30., 100.)
                                .step(1.)
                                .disabled(!lossy)
                                .on_commit(cx.listener(|this, value, _, cx| {
                                    this.quality = (*value as u8).clamp(30, 100);
                                    this.refresh_preview(cx);
                                    cx.notify();
                                })),
                        ),
                    ))
                    .child(image_field(tr(language, "image.width"), self.width.clone()))
                    .child(image_field(
                        tr(language, "image.height"),
                        self.height.clone(),
                    ))
                    .child(
                        Checkbox::new(tr(language, "image.keepRatio"), self.lock_aspect)
                            .id("image-keep-ratio")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.lock_aspect = *value;
                                this.refresh_preview(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Switch::new(self.grayscale)
                            .label(tr(language, "image.grayscale"))
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.grayscale = *value;
                                this.refresh_preview(cx);
                                cx.notify();
                            })),
                    ),
            );
            if !lossy {
                body = body.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(theme::text_secondary())
                        .child(tr(language, "image.qualityJpegOnly")),
                );
            }
            // 原版 `.image-section`：带边框的「文字水印」区块
            let wm_size = self.wm_size;
            let wm_opacity = self.wm_opacity;
            let positions = [
                tr(language, "image.posSe"),
                tr(language, "image.posSw"),
                tr(language, "image.posNe"),
                tr(language, "image.posNw"),
                tr(language, "image.posCenter"),
            ];
            let mut section = div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(12.))
                .border_1()
                .border_color(theme::border())
                .rounded(px(8.))
                .child(
                    Checkbox::new(tr(language, "image.watermark"), self.wm_on)
                        .id("image-wm-on")
                        .on_change(cx.listener(|this, value, _, cx| {
                            this.wm_on = *value;
                            this.refresh_preview(cx);
                            cx.notify();
                        })),
                );
            if self.wm_on {
                section = section.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_x(px(16.))
                        .gap_y(px(12.))
                        // 原版 `.image-field.grow{flex:1;min-width:200px}`
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .flex_1()
                                .min_w(px(200.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(theme::text_secondary())
                                        .child(tr(language, "image.wmText")),
                                )
                                .child(self.wm_text.clone()),
                        )
                        .child(image_field(
                            format!("{} · {wm_size}", tr(language, "image.wmSize")),
                            div().flex().w(px(160.)).child(
                                Slider::new("image-wm-size", wm_size as f32)
                                    .range(8., 120.)
                                    .step(1.)
                                    .on_commit(cx.listener(|this, value, _, cx| {
                                        this.wm_size = (*value as u32).clamp(8, 120);
                                        this.refresh_preview(cx);
                                        cx.notify();
                                    })),
                            ),
                        ))
                        .child(image_field(
                            format!("{} · {wm_opacity}%", tr(language, "image.wmOpacity")),
                            div().flex().w(px(160.)).child(
                                Slider::new("image-wm-opacity", wm_opacity as f32)
                                    .range(5., 100.)
                                    .step(5.)
                                    .on_commit(cx.listener(|this, value, _, cx| {
                                        this.wm_opacity = (*value as u8).clamp(5, 100);
                                        this.refresh_preview(cx);
                                        cx.notify();
                                    })),
                            ),
                        ))
                        .child(image_field(
                            tr(language, "image.wmPos"),
                            common::dropdown(
                                "image-wm-pos",
                                positions.clone(),
                                self.wm_pos,
                                self.open_select == Some("image-wm-pos"),
                                cx,
                                |this, index, cx| {
                                    this.wm_pos = index;
                                    this.refresh_preview(cx);
                                },
                            ),
                        )),
                );
            }
            body = body.child(section);
            // 原版 `.image-actions{display:flex;gap:10px;justify-content:flex-end}`
            body = body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        Button::new(tr(language, "image.rotate"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rotation = (this.rotation + 1) % 4;
                                this.refresh_preview(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(tr(language, "image.reset"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    )
                    .child(
                        Button::new(tr(language, "common.save"))
                            .primary()
                            .loading(self.loading)
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.transform_and_save(cx))),
                    ),
            );
        }
        if let Some(status) = &self.status {
            // 原版 `.image-ok{color:#4a9d5b;font-size:13px}`
            body = body.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .text_color(style::success())
                    .child(format!("✓ {status}")),
            );
        }
        let mut root = div()
            // ToastStack 是 deferred + absolute，需要一个 relative 根来锚定，否则浮层无定位上下文而不可见
            .id("image-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .child(body);
        if !self.toasts.is_empty() {
            root = root.child(
                ToastStack::new(self.toasts.snapshot()).on_close(cx.listener(
                    |this, index, _, cx| {
                        this.toasts.close_at(*index);
                        cx.notify();
                    },
                )),
            );
        }
        root
    }
}

impl common::ToastHost for ImageTool {
    fn toasts_mut(&mut self) -> &mut common::TimedToasts {
        &mut self.toasts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> image::RgbaImage {
        let mut image = image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 128, 250, 128]));
        image.put_pixel(0, 0, image::Rgba([255, 0, 0, 0]));
        image
    }

    #[test]
    fn jpeg_encoding_accepts_translucent_input() {
        // 以前直接把 Rgba8 交给 JpegEncoder，image 0.25 会返回 Err，保存必然失败
        let bytes = encode_image(sample(), image::ImageFormat::Jpeg, 85).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!((decoded.width(), decoded.height()), (4, 2));
    }

    #[test]
    fn flatten_mattes_alpha_on_white() {
        let flat = flatten_to_rgb(&sample());
        // 完全透明的角点变成纯白
        assert_eq!(flat.get_pixel(0, 0).0, [255, 255, 255]);
        // 半透明像素按 50% 往白色方向混合
        let blended = flat.get_pixel(1, 0).0;
        assert!(
            blended[0] > 100 && blended[0] < 160,
            "red channel {blended:?}"
        );
        assert!(
            blended[1] > 190 && blended[1] < 220,
            "green channel {blended:?}"
        );
        assert!(blended[2] > 250, "blue channel {blended:?}");
    }

    #[test]
    fn png_and_webp_still_round_trip() {
        for format in [image::ImageFormat::Png, image::ImageFormat::WebP] {
            let bytes = encode_image(sample(), format, 85).unwrap();
            let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!((decoded.width(), decoded.height()), (4, 2));
        }
    }

    #[test]
    fn single_edge_resize_keeps_aspect() {
        let pixels = image::RgbaImage::from_pixel(200, 100, image::Rgba([1, 2, 3, 255]));
        let half = transform_pixels(&pixels, Some(100), None, 0, false).unwrap();
        assert_eq!((half.width(), half.height()), (100, 50));
        let tall = transform_pixels(&pixels, None, Some(50), 0, false).unwrap();
        assert_eq!((tall.width(), tall.height()), (100, 50));
        let none = transform_pixels(&pixels, None, None, 0, false).unwrap();
        assert_eq!((none.width(), none.height()), (200, 100));
    }

    #[test]
    fn rotation_swaps_dimensions() {
        let pixels = image::RgbaImage::from_pixel(30, 10, image::Rgba([1, 2, 3, 255]));
        let turned = transform_pixels(&pixels, None, None, 1, false).unwrap();
        assert_eq!((turned.width(), turned.height()), (10, 30));
    }
}
