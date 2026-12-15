use std::path::PathBuf;

use gpui::{
    Context, CursorStyle, Entity, FocusHandle, Focusable, FontWeight, IntoElement, ParentElement,
    Render, Styled, Window, div, prelude::*, px,
};
use gpui_widgets::{TextArea, ToastItem, ToastStack, theme};

use crate::{common, style};
use glyph_core::Settings;
use glyph_core::i18n::tr;
use glyph_services::encoding;

/// 下拉候选的第 0 项是「自动检测」，其余对应 `encoding::ENCODINGS`
const AUTO: usize = 0;

pub struct FileTool {
    settings: Entity<Settings>,
    path: Option<PathBuf>,
    from: usize,
    to: usize,
    preview: Entity<TextArea>,
    focus_handle: FocusHandle,
    detected: Option<String>,
    open_select: Option<&'static str>,
    loading: bool,
    error: Option<String>,
    notice: Option<String>,
    toasts: common::TimedToasts,
}

impl FileTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        Self {
            settings,
            path: None,
            from: AUTO,
            to: 0,
            preview: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .placeholder("—")
                    // 原版 `.file-preview{flex:1;min-height:160px}`；gpui 的 TextArea 只吃显式高度，
                    // 560 是 1320×850 窗口下选完文件后仍能填满剩余高度、且不溢出取值行的尺寸
                    .height(px(560.))
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
            }),
            focus_handle: cx.focus_handle(),
            detected: None,
            open_select: None,
            loading: false,
            error: None,
            notice: None,
            toasts: common::TimedToasts::new(),
        }
    }

    fn source_label(&self) -> &'static str {
        if self.from == AUTO {
            ""
        } else {
            encoding::ENCODINGS[self.from - 1].1
        }
    }

    fn to_label(&self) -> &'static str {
        encoding::ENCODINGS[self.to.min(encoding::ENCODINGS.len() - 1)].1
    }

    pub(crate) fn select_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = Some(path.clone());
        self.detected = None;
        self.error = None;
        self.notice = None;
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { encoding::preview(&path) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((text, encoding)) => {
                        // 检测结果只用于展示：写回源编码会让「自动检测」变成一次真实标签查询，
                        // 而像 "UTF-8 (BOM)" 这种展示名未必能被重新解析
                        this.detected = Some(encoding);
                        this.preview
                            .update(cx, |preview, cx| preview.set_text_silent(text, cx));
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

    /// 原版把整块 `.file-drop` 当按钮用，没有独立的「选择文件」控件
    fn pick(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_file() })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(path) = picked {
                    this.select_path(path, cx);
                }
            });
        })
        .detach();
    }

    fn convert(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let from = self.source_label().to_string();
        let to = self.to_label().to_string();
        let default_name = common::file_name(&path);
        self.loading = true;
        self.error = None;
        self.notice = None;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let output = rfd::FileDialog::new()
                        .set_file_name(&default_name)
                        .save_file();
                    let Some(output) = output else {
                        return Ok::<
                            Option<((String, String), PathBuf)>,
                            glyph_services::error::GlyphError,
                        >(None);
                    };
                    encoding::convert(&path, &from, &to, &output).map(|pair| Some((pair, output)))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Some(((source, target), output))) => {
                        let language = this.settings.read(cx).language;
                        this.notice = Some(if matches!(language, glyph_core::Language::Zh) {
                            format!(
                                "{}（{source} → {target}）\n{}：{}",
                                tr(language, "file.done"),
                                tr(language, "file.savedTo"),
                                output.display()
                            )
                        } else {
                            format!(
                                "{} ({source} → {target})\n{}: {}",
                                tr(language, "file.done"),
                                tr(language, "file.savedTo"),
                                output.display()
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

impl Focusable for FileTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl common::DropdownHost for FileTool {
    fn set_open_select(&mut self, id: Option<&'static str>) {
        self.open_select = id;
    }
}

impl Render for FileTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        // 原版 `.file-body{flex:1;overflow-y:auto;padding:18px 22px;gap:14px}`
        let mut body = div()
            .id("file-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.))
            .px(px(22.))
            .py(px(18.))
            .overflow_y_scroll();
        // 原版 `.file-drop`：1.5px 虚线圆角框，整块可点，选中后就地换成文件名 + 检测编码。
        // gpui 没有虚线描边，退化成 1px 实线。
        let picked = self
            .path
            .as_ref()
            .map(|path| (common::file_name(path), self.detected.clone()));
        let drop = div()
            .id("file-drop")
            .flex_shrink_0()
            .border_1()
            .border_color(theme::border())
            .rounded(px(10.))
            .p(px(26.))
            .text_center()
            .cursor(CursorStyle::PointingHand)
            .hover(|drop| drop.bg(style::surface()))
            .child(match picked {
                Some((name, detected)) => div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .text_color(theme::text_secondary())
                            .child(tr(language, "file.detected"))
                            .child("：")
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::primary())
                                    .child(detected.unwrap_or_else(|| "—".to_string())),
                            ),
                    )
                    .into_any_element(),
                None => div()
                    .text_size(px(14.))
                    .text_color(theme::text_secondary())
                    .child(tr(language, "file.dropHint"))
                    .into_any_element(),
            })
            .on_click(cx.listener(|this, _, _, cx| this.pick(cx)));
        body = body.child(drop);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .flex_shrink_0()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::danger())
                    .bg(style::surface())
                    .text_size(px(13.))
                    .text_color(theme::danger())
                    .child(format!("⚠ {error}")),
            );
        }
        if self.path.is_some() {
            let labels: Vec<String> = encoding::ENCODINGS
                .iter()
                .map(|(label, _)| (*label).to_string())
                .collect();
            let from_items: Vec<String> = std::iter::once(tr(language, "file.auto"))
                .chain(labels.iter().cloned())
                .collect();
            let to_items = labels;
            let from = self.from;
            let to = self.to;
            let loading = self.loading;
            // 原版 `.file-row`：单行横排「源编码 [选择] 目标编码 [选择] [转换并保存]」
            body = body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(common::field_label(tr(language, "file.from")))
                    .child(div().w(px(180.)).flex_shrink_0().child(common::dropdown(
                        "file-from",
                        from_items,
                        from,
                        self.open_select == Some("file-from"),
                        cx,
                        |this, index, _| this.from = index,
                    )))
                    .child(common::field_label(tr(language, "file.to")))
                    .child(div().w(px(180.)).flex_shrink_0().child(common::dropdown(
                        "file-to",
                        to_items,
                        to,
                        self.open_select == Some("file-to"),
                        cx,
                        |this, index, _| this.to = index,
                    )))
                    .child(
                        common::action_button(tr(language, "file.convert"))
                            .loading(loading)
                            .disabled(loading)
                            .on_click(cx.listener(|this, _, _, cx| this.convert(cx))),
                    ),
            );
        }
        if let Some(notice) = &self.notice {
            // 原版 `.file-ok`：强调色等宽小字，不是横幅
            body = body.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(13.))
                    .font_family(style::MONO)
                    .text_color(theme::primary())
                    .child(notice.clone()),
            );
        }
        body = body
            .child(common::section_head(tr(language, "file.preview")))
            .child(div().flex().flex_shrink_0().child(self.preview.clone()));
        let mut root = div()
            // ToastStack 是 deferred + absolute，需要一个 relative 根来锚定，否则浮层无定位上下文而不可见
            .id("file-root")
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

impl common::ToastHost for FileTool {
    fn toasts_mut(&mut self) -> &mut common::TimedToasts {
        &mut self.toasts
    }
}
