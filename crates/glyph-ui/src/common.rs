use std::{path::Path, rc::Rc, sync::Arc, time::Duration};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, CursorStyle, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderImage, StatefulInteractiveElement, Styled, canvas, div, px,
};
use gpui_widgets::{
    Button, ToastItem,
    input::text_area::{CodeToken, Highlighter},
    svg_path::{paint_svg_stroke, svg_segments},
    theme,
};

/// 原版 `.dev-tabs` / `.pdf-tabs`：`--surface` 底色 + 下边框的标签条
pub fn tab_bar(gap: f32, pad_x: f32, pad_y: f32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(px(gap))
        .px(px(pad_x))
        .py(px(pad_y))
        .border_b_1()
        .border_color(theme::border())
        .bg(crate::style::surface())
}

/// 标签条里的一个胶囊：静止态透明底灰字，选中态实色主色 + `--accent-fg`
pub fn tab_pill(
    id: gpui::ElementId,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    pad_x: f32,
    pad_y: f32,
) -> gpui::Stateful<Div> {
    let mut pill = div()
        .id(id)
        .flex_shrink_0()
        .px(px(pad_x))
        .py(px(pad_y))
        .rounded(px(6.))
        .cursor(CursorStyle::PointingHand)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into());
    if selected {
        pill = pill
            .bg(theme::primary())
            .text_color(crate::style::accent_fg());
    } else {
        pill = pill.text_color(theme::text_secondary()).hover(|pill| {
            pill.bg(crate::style::surface_hover())
                .text_color(theme::text())
        });
    }
    pill
}

/// 原版 `.seg` 一族的尺寸档：各面板的 padding / 字号略有差异，逐值取自 CSS
pub struct SegStyle {
    pad_x: f32,
    pad_y: f32,
    font: f32,
    full: bool,
    gap: f32,
}

impl SegStyle {
    /// 原版 `.seg`（OCR 引擎 / 供应商）：`padding:4px 12px; font-size:12px`
    pub fn compact() -> Self {
        Self {
            pad_x: 12.,
            pad_y: 4.,
            font: 12.,
            full: false,
            gap: 0.,
        }
    }

    /// 原版 PDF / FTP 的 `.seg`：`padding:8px 18px; font-size:13px`
    pub fn roomy() -> Self {
        Self {
            pad_x: 18.,
            pad_y: 8.,
            font: 13.,
            full: false,
            gap: 0.,
        }
    }

    /// 原版 `.view-toggle`：`padding:3px 12px; font-size:12px`
    pub fn toggle() -> Self {
        Self {
            pad_x: 12.,
            pad_y: 3.,
            font: 12.,
            full: false,
            gap: 0.,
        }
    }

    /// 原版 `.seg seg-full`（FTP 协议）：整行等分、`padding:9px 0`
    pub fn full_row() -> Self {
        Self {
            pad_x: 0.,
            pad_y: 9.,
            font: 13.,
            full: true,
            gap: 0.,
        }
    }

    /// 原版 `.setting-row button`：独立描边块 + 6px 间距
    pub fn row() -> Self {
        Self {
            pad_x: 8.,
            pad_y: 4.,
            font: 12.,
            full: true,
            gap: 6.,
        }
    }

    /// 原版 `.tabs button`：`padding:8px 14px; font-size:12.5px`
    pub fn bar() -> Self {
        Self {
            pad_x: 14.,
            pad_y: 8.,
            font: 12.5,
            full: false,
            gap: 0.,
        }
    }

    /// 原版 `.resp-tabs button`：`padding:6px 12px; font-size:12.5px`
    pub fn resp() -> Self {
        Self {
            pad_x: 12.,
            pad_y: 6.,
            font: 12.5,
            full: false,
            gap: 0.,
        }
    }
}

/// 原版 `.seg` / `.view-toggle` / `.mode-switch` / `.setting-row`：
/// 描边轨道 + 单元格分隔线，选中格为实色主色 + `--accent-fg`（控件库的分段器是白底浮层，对不上）
pub fn seg(
    id: &'static str,
    items: impl IntoIterator<Item = impl Into<gpui::SharedString>>,
    active: usize,
    style: SegStyle,
    on_select: impl Fn(&usize, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    let SegStyle {
        pad_x,
        pad_y,
        font,
        full,
        gap,
    } = style;
    let on_select = Rc::new(on_select);
    // `gap > 0` 是原版 `.setting-row`：每格独立描边圆角，而不是拼接轨道
    let split = gap > 0.;
    let mut track = div()
        .flex()
        .items_center()
        .when(split, |track| track.gap(px(gap)))
        .when(!split, |track| {
            track
                .border_1()
                .border_color(theme::border())
                .rounded(px(6.))
                .overflow_hidden()
                .bg(crate::style::bg())
        });
    for (index, label) in items.into_iter().enumerate() {
        let selected = index == active;
        let cell = div()
            .text_center()
            .px(px(pad_x))
            .py(px(pad_y))
            .text_size(px(font))
            .font_weight(FontWeight::MEDIUM)
            .cursor(CursorStyle::PointingHand)
            .when(full, |cell| cell.flex_1())
            .when(!full, |cell| cell.flex_shrink_0())
            .when(!split && index > 0, |cell| {
                cell.border_l_1().border_color(theme::border())
            })
            .when(split, |cell| {
                cell.border_1().rounded(px(5.)).border_color(if selected {
                    theme::primary()
                } else {
                    theme::border()
                })
            })
            .when(split && !selected, |cell| {
                cell.bg(crate::style::surface()).text_color(theme::text())
            })
            .when(selected, |cell| {
                cell.bg(theme::primary())
                    .text_color(crate::style::accent_fg())
            })
            .when(!selected && !split, |cell| {
                cell.text_color(theme::text_secondary())
            })
            .child(label.into());
        let cell = cell.id(gpui::ElementId::NamedInteger(id.into(), index as u64));
        let cell = if selected {
            cell
        } else {
            cell.hover(|cell| {
                cell.bg(if split {
                    crate::style::surface_hover()
                } else {
                    crate::style::surface()
                })
                .text_color(theme::text())
            })
        };
        let handler = on_select.clone();
        track = track.child(cell.on_click(move |_, window, cx| {
            handler(&index, window, cx);
        }));
    }
    track
}

/// 原版 `.tabs` / `.resp-tabs`：透明底 + 2px 下划线，选中态正文色加粗
pub fn underline_tab(
    id: &'static str,
    index: usize,
    label: impl IntoElement,
    selected: bool,
    style: SegStyle,
    on_select: impl Fn(&usize, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let tab = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .px(px(style.pad_x))
        .py(px(style.pad_y))
        .text_size(px(style.font))
        .cursor(CursorStyle::PointingHand)
        .border_b_2()
        .when(selected, |tab| {
            tab.text_color(theme::text())
                .font_weight(FontWeight::SEMIBOLD)
                .border_color(theme::primary())
        })
        .when(!selected, |tab| {
            tab.text_color(theme::text_secondary())
                .border_color(gpui::transparent_black())
        })
        .child(label)
        .id(gpui::ElementId::NamedInteger(id.into(), index as u64));
    let tab = if selected {
        tab
    } else {
        tab.hover(|tab| tab.text_color(theme::text()))
    };
    tab.on_click(move |_, window, cx| on_select(&index, window, cx))
}

/// 原版 readonly 输出框仍是正文色文字（`.dev-io` 不区分可编辑/只读）。
/// TextArea 禁用态会退到 `color_text_disabled`，用逐行高亮器把颜色钉回来。
pub fn solid_output_text() -> Highlighter {
    Rc::new(|line: &str| vec![CodeToken::new(0..line.len(), theme::text())])
}

pub fn line_icon(path: &'static str, size: f32, color: Hsla) -> impl IntoElement {
    line_icon_stroke(path, size, color, 1.6)
}

/// 同上，但线宽按 viewBox 单位自行指定（原版每处 `stroke-width` 不同）
pub fn line_icon_stroke(
    path: &'static str,
    size: f32,
    color: Hsla,
    stroke: f32,
) -> impl IntoElement {
    let segments = svg_segments(path);
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            paint_svg_stroke(bounds, (0., 0., 24., 24.), &segments, color, stroke, window);
        },
    )
    .w(px(size))
    .h(px(size))
    .flex_shrink_0()
}

/// 原版 `.ocr-head` / `.shot-head`：22px 粗标题 + 13px 灰色说明
pub fn tool_header(
    title: impl Into<gpui::SharedString>,
    subtitle: impl Into<gpui::SharedString>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(22.))
                .font_weight(FontWeight::BOLD)
                .line_height(px(28.))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(theme::text_secondary())
                .child(subtitle.into()),
        )
}

pub fn action_button(label: impl Into<gpui::SharedString>) -> Button {
    Button::new(label).secondary()
}

pub fn primary_button(label: impl Into<gpui::SharedString>) -> Button {
    Button::new(label).primary()
}

pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::border())
        .bg(crate::style::bg())
}

/// `.cfg-label`：12px 灰色字段名
pub fn field_label(label: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::text_secondary())
        .child(label.into())
}

/// `.dev-section-head`：12px 字距分明的分组标题（gpui 无 text-transform，拉丁文案自行大写）
pub fn section_head(label: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(theme::text_secondary())
        .child(label.into())
}

pub fn empty_state(
    title: impl Into<gpui::SharedString>,
    description: impl Into<gpui::SharedString>,
) -> AnyElement {
    gpui_widgets::Empty::new(title)
        .description(description)
        .into_any_element()
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

/// gpui 的 `RenderImage` 要求 BGRA（`platform.rs` 的 `decode_static_image_from_decoder` 解码后
/// 逐像素 `swap(0, 2)`），直接把 `image` 的 RGBA 交给 `Frame::new` 会红蓝互换
pub fn render_image(mut pixels: image::RgbaImage) -> Arc<RenderImage> {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// 原版各面板的 `/\.(png|jpe?g|bmp|webp|gif|tiff?)$/i` 拖拽白名单
pub fn is_image_ext(extension: &str) -> bool {
    matches!(
        extension,
        "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif" | "tif" | "tiff"
    )
}

pub fn format_bytes(bytes: usize) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

pub fn max_content_width(width: glyph_core::LineWidth) -> gpui::Pixels {
    px(match width {
        glyph_core::LineWidth::Compact => 720.0,
        glyph_core::LineWidth::Standard => 860.0,
        glyph_core::LineWidth::Wide => 1200.0,
    })
}

/// `Select` 是受控组件（`open` + `on_open_change`），宿主只需存一个「当前展开的下拉 id」
pub trait DropdownHost: 'static {
    fn set_open_select(&mut self, id: Option<&'static str>);
}

pub fn dropdown<T: DropdownHost>(
    id: &'static str,
    items: impl IntoIterator<Item = impl Into<gpui::SharedString>>,
    selected: usize,
    open: bool,
    cx: &mut gpui::Context<T>,
    on_pick: impl Fn(&mut T, usize, &mut gpui::Context<T>) + 'static,
) -> gpui_widgets::Select {
    gpui_widgets::Select::new(id, items, selected)
        .open(open)
        .on_open_change(cx.listener(|this, open: &bool, _, cx| {
            this.set_open_select(open.then_some(id));
            cx.notify();
        }))
        .on_select(cx.listener(move |this, index: &usize, _, cx| {
            on_pick(this, *index, cx);
            this.set_open_select(None);
            cx.notify();
        }))
}

/// 原版 `showToast` 的自动关闭时长（FileTool/ImageTool/DevTool/PdfTool 均为 2600ms）。
pub const TOAST_TTL: Duration = Duration::from_millis(2600);

/// gpui-widgets 0.4.1 里无状态的 `ToastStack::new(items).on_close(..)` 只渲染卡片和
/// 手动关闭按钮，并不会自动消失（自动消失的 `NoticeTimer` 只在有状态的 `ToastHost`
/// 实体里跑）。这里补上按条目的定时移除，让各工具的提示行为跟原版一致。
///
/// 每条 toast 带一个自增 ticket，到期时只删自己那一条，避免误删期间新弹出的提示。
#[derive(Default)]
pub struct TimedToasts {
    items: Vec<ToastItem>,
    tickets: Vec<u64>,
    seq: u64,
}

impl TimedToasts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 交给 `ToastStack::new` 的快照。
    pub fn snapshot(&self) -> Vec<ToastItem> {
        self.items.clone()
    }

    /// 手动关闭某条（渲染下标），同步删掉对应 ticket 保持对齐。
    pub fn close_at(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
            self.tickets.remove(index);
        }
    }
}

/// 持有 `TimedToasts` 的工具实体。
pub trait ToastHost: 'static {
    fn toasts_mut(&mut self) -> &mut TimedToasts;
}

/// 推入一条 toast：同屏最多 3 条（超出丢最旧），并在 `TOAST_TTL` 后自动移除。
/// `this` 与 `cx` 来自 `entity.update(cx, |this, cx| ..)`，两者独立借用。
pub fn push_toast<T: ToastHost>(this: &mut T, cx: &mut gpui::Context<T>, toast: ToastItem) {
    let ticket = {
        let toasts = this.toasts_mut();
        toasts.seq += 1;
        let ticket = toasts.seq;
        toasts.items.push(toast);
        toasts.tickets.push(ticket);
        if toasts.items.len() > 3 {
            toasts.items.remove(0);
            toasts.tickets.remove(0);
        }
        ticket
    };
    cx.spawn(async move |entity, cx| {
        cx.background_executor().timer(TOAST_TTL).await;
        let _ = entity.update(cx, |this, cx| {
            let toasts = this.toasts_mut();
            if let Some(index) = toasts.tickets.iter().position(|held| *held == ticket) {
                toasts.tickets.remove(index);
                toasts.items.remove(index);
                cx.notify();
            }
        });
    })
    .detach();
    cx.notify();
}
