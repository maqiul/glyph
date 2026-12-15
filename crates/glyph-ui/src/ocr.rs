use std::path::PathBuf;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use gpui::{
    Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement, ParentElement, Render,
    Styled, Window, div, prelude::*, px,
};
use gpui_widgets::{Button, Spinner, TextArea, TextInput, theme};

use crate::{common, style};
use glyph_core::i18n::tr;
use glyph_core::{Language, OcrEngine, OcrProvider, Settings, ToolId};
use glyph_services::{ocr, ocr_cloud};

enum OcrSource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

impl OcrSource {
    /// 本地文件走直接路径，读不到时的报错仍保留原版 `识别失败：路径：原因` 的形状
    fn precheck(&self, language: Language) -> Result<(), String> {
        if let Self::File(path) = self {
            std::fs::File::open(path)
                .map(|_| ())
                .map_err(|error| failed(language, &format!("{}：{error}", path.display())))?;
        }
        Ok(())
    }
}

pub struct OcrTool {
    settings: Entity<Settings>,
    output: Entity<TextArea>,
    api_key: Entity<TextInput>,
    secret_key: Entity<TextInput>,
    focus_handle: FocusHandle,
    language: Language,
    loading: bool,
    copied: bool,
    source_name: Option<String>,
    error: Option<String>,
}

impl OcrTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let (language, api_key_text, secret_key_text) = {
            let settings = settings.read(cx);
            (
                settings.language,
                settings.ocr_api_key.clone(),
                settings.ocr_secret_key.clone(),
            )
        };
        let entity = cx.entity();
        let api_key = cx.new(|cx| {
            let entity = entity.clone();
            TextInput::new(cx)
                .placeholder(tr(language, "ocr.apiKey"))
                .on_change(move |text, _, cx| {
                    let text = text.to_string();
                    entity.update(cx, |this, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.ocr_api_key = text;
                            cx.notify();
                        });
                    });
                })
        });
        let secret_key = cx.new(|cx| {
            let entity = entity.clone();
            TextInput::new(cx)
                .placeholder(tr(language, "ocr.secretKey"))
                .masked(true)
                .on_change(move |text, _, cx| {
                    let text = text.to_string();
                    entity.update(cx, |this, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.ocr_secret_key = text;
                            cx.notify();
                        });
                    });
                })
        });
        api_key.update(cx, |input, cx| input.set_text_silent(api_key_text, cx));
        secret_key.update(cx, |input, cx| input.set_text_silent(secret_key_text, cx));
        Self {
            settings,
            output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .placeholder(tr(language, "ocr.empty"))
                    // 原版 `.ocr-text{flex:1;min-height:300px}`；gpui 的 TextArea 只吃显式高度，
                    // 560 是 1320×850 窗口下顶栏 + 配置条之下刚好填满剩余空间的尺寸
                    .height(px(560.))
                    .text_size(14.)
                    .highlighter(common::solid_output_text())
            }),
            api_key,
            secret_key,
            focus_handle: cx.focus_handle(),
            language,
            loading: false,
            copied: false,
            source_name: None,
            error: None,
        }
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        // 原版只有 `.ocr-error` 这一处内联提示，不额外弹 toast
        self.error = Some(message);
        cx.notify();
    }

    fn sync_language(&mut self, language: Language, cx: &mut Context<Self>) {
        if self.language == language {
            return;
        }
        self.language = language;
        self.api_key.update(cx, |input, _| {
            input.set_placeholder(tr(language, "ocr.apiKey"))
        });
        self.secret_key.update(cx, |input, _| {
            input.set_placeholder(tr(language, "ocr.secretKey"))
        });
        self.output.update(cx, |area, _| {
            area.set_placeholder(tr(language, "ocr.empty"))
        });
    }

    /// 原版按钮直接开文件对话框并立刻识别，没有单独的「已选文件」状态
    fn pick_and_recognize(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .add_filter(
                            "Image",
                            &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tiff"],
                        )
                        .pick_file()
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                let Some(path) = picked else { return };
                let name = common::file_name(&path);
                this.recognize(OcrSource::File(path), name, cx);
            });
        })
        .detach();
    }

    /// 面板处于激活态时，应用级文件拖入按原版语义直接送识别
    pub(crate) fn drop_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = common::file_name(&path);
        self.recognize(OcrSource::File(path), name, cx);
    }

    fn recognize_clipboard(&mut self, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let bytes = match glyph_platform::system::read_image_png() {
            Ok(bytes) => bytes,
            Err(_) => {
                self.fail(tr(language, "ocr.noClipboardImg").to_string(), cx);
                return;
            }
        };
        let name = tr(language, "ocr.clipboard");
        self.recognize(OcrSource::Bytes(bytes), name, cx);
    }

    fn recognize(&mut self, source: OcrSource, name: String, cx: &mut Context<Self>) {
        let settings = self.settings.read(cx).clone();
        let language = settings.language;
        self.loading = true;
        self.copied = false;
        self.error = None;
        self.source_name = Some(name);
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    source.precheck(language)?;
                    let provider = match settings.ocr_provider {
                        OcrProvider::Baidu => "baidu",
                        OcrProvider::Ali => "ali",
                        OcrProvider::Tencent => "tencent",
                    };
                    match source {
                        OcrSource::File(path) => match settings.ocr_engine {
                            OcrEngine::Local => ocr::recognize_file(&path)
                                .map_err(|error| failed(language, &error.to_string())),
                            OcrEngine::Cloud => ocr_cloud::recognize_cloud(
                                &path,
                                provider,
                                &settings.ocr_api_key,
                                &settings.ocr_secret_key,
                            )
                            .map_err(|error| failed(language, &error.to_string())),
                        },
                        OcrSource::Bytes(bytes) => {
                            let image_base64 = STANDARD.encode(&bytes);
                            match settings.ocr_engine {
                                OcrEngine::Local => ocr::recognize_base64(&image_base64)
                                    .map_err(|error| failed(language, &error.to_string())),
                                OcrEngine::Cloud => ocr_cloud::recognize_cloud_base64(
                                    &image_base64,
                                    provider,
                                    &settings.ocr_api_key,
                                    &settings.ocr_secret_key,
                                )
                                .map_err(|error| failed(language, &error.to_string())),
                            }
                        }
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(text) => {
                        this.output
                            .update(cx, |output, cx| output.set_text_silent(text, cx));
                    }
                    Err(error) => {
                        // 原版 `recognize` 出错时清空旧结果，避免上次识别文本残留
                        this.output
                            .update(cx, |output, cx| output.set_text_silent("", cx));
                        this.fail(error.to_string(), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.output.read(cx).text().to_string();
        if text.is_empty() {
            return;
        }
        if let Err(error) = glyph_platform::system::copy_text(&text) {
            self.fail(error.to_string(), cx);
            return;
        }
        self.copied = true;
        cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        })
        .detach();
    }
}

/// 原版 `t('ocr.failed', { msg })`：识别链路上的异常都套这层前缀
fn failed(language: Language, msg: &str) -> String {
    tr(language, "ocr.failed").replace("{msg}", msg)
}

/// 原版 `.ocr-stats`：`{n} 字符 · {n} 行`，行数按 `split('\n')` 计（结尾换行算空行）
fn stats_line(language: Language, text: &str) -> String {
    let chars = text.encode_utf16().count();
    let lines = if text.is_empty() {
        0
    } else {
        text.split('\n').count()
    };
    format!(
        "{} · {}",
        tr(language, "ocr.chars").replace("{n}", &chars.to_string()),
        tr(language, "ocr.lines").replace("{n}", &lines.to_string()),
    )
}

/// 原版 `.cfg-group`：12px 灰色字段名紧跟控件
fn cfg_group(label: impl Into<gpui::SharedString>, control: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme::text_secondary())
                .whitespace_nowrap()
                .child(label.into()),
        )
        .child(control)
}

impl Focusable for OcrTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for OcrTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        self.sync_language(language, cx);
        let engine = self.settings.read(cx).ocr_engine;
        let provider = self.settings.read(cx).ocr_provider;
        let text = self.output.read(cx).text().to_string();
        let source_name = self.source_name.clone();
        let error = self.error.clone();
        let loading = self.loading;
        let copied = self.copied;
        // 原版 `.ocr-tool{padding:24px 28px;gap:16px;overflow-y:auto}`
        let mut body = div()
            .id("ocr-body")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(28.))
            .py(px(24.))
            .overflow_y_scroll();

        // ---- `.ocr-toolbar`：标题 + 说明，右侧两个动作按钮 ----
        let hint = if engine == OcrEngine::Cloud {
            "ocr.cloudNote"
        } else {
            "ocr.hint"
        };
        body = body.child(
            div()
                .flex_shrink_0()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(20.))
                .child(common::tool_header(
                    tr(language, "ocr.title"),
                    tr(language, hint),
                ))
                .child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .gap(px(8.))
                        .child(
                            Button::new(tr(language, "ocr.pickImage"))
                                .primary()
                                .loading(loading)
                                .disabled(loading)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.pick_and_recognize(cx)),
                                ),
                        )
                        .child(
                            Button::new(tr(language, "ocr.clipboardBtn"))
                                .secondary()
                                .disabled(loading)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.recognize_clipboard(cx)),
                                ),
                        ),
                ),
        );

        // ---- `.ocr-config`：描边胶囊条，云端模式追加服务商与两组密钥 ----
        let mut config = div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(16.))
            .px(px(14.))
            .py(px(12.))
            .border_1()
            .border_color(theme::border())
            .rounded(px(8.))
            .bg(style::surface())
            .child(cfg_group(
                tr(language, "ocr.engine"),
                common::seg(
                    "ocr-engine",
                    [tr(language, "ocr.local"), tr(language, "ocr.cloud")],
                    if engine == OcrEngine::Local { 0 } else { 1 },
                    common::SegStyle::compact(),
                    cx.listener(|this, index, _, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.ocr_engine = if *index == 0 {
                                OcrEngine::Local
                            } else {
                                OcrEngine::Cloud
                            };
                            cx.notify();
                        });
                    }),
                ),
            ));
        if engine == OcrEngine::Cloud {
            config = config
                .child(cfg_group(
                    tr(language, "ocr.provider"),
                    common::seg(
                        "ocr-provider",
                        [
                            tr(language, "ocr.baidu"),
                            tr(language, "ocr.ali"),
                            tr(language, "ocr.tencent"),
                        ],
                        match provider {
                            OcrProvider::Baidu => 0,
                            OcrProvider::Ali => 1,
                            OcrProvider::Tencent => 2,
                        },
                        common::SegStyle::compact(),
                        cx.listener(|this, index, _, cx| {
                            this.settings.update(cx, |settings, cx| {
                                settings.ocr_provider = match index {
                                    0 => OcrProvider::Baidu,
                                    1 => OcrProvider::Ali,
                                    _ => OcrProvider::Tencent,
                                };
                                cx.notify();
                            });
                        }),
                    ),
                ))
                // 原版 `.cfg-keys{flex:1;min-width:260px}` + `.key-input{flex:1;min-width:120px}`
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(260.))
                        .gap(px(8.))
                        .child(div().flex_1().min_w(px(120.)).child(self.api_key.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(120.))
                                .child(self.secret_key.clone()),
                        ),
                );
        }
        body = body.child(config);

        // ---- `.ocr-error`：描边红字块，不是横幅 ----
        if let Some(error) = &error {
            body = body.child(
                div()
                    .flex_shrink_0()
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

        // ---- 识别中 / 结果 / 空态三选一 ----
        if loading {
            body = body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .py(px(40.))
                    .text_size(px(14.))
                    .text_color(theme::text_secondary())
                    .child(Spinner::new().size(px(18.)).color(theme::primary()))
                    .child(tr(language, "ocr.recognizing")),
            );
        } else if !text.is_empty() || source_name.is_some() {
            body = body.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(source_name.unwrap_or_default()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(theme::text_secondary())
                                    .child(stats_line(language, &text)),
                            )
                            .child(
                                Button::new(if copied {
                                    tr(language, "ocr.copied")
                                } else {
                                    tr(language, "common.copy")
                                })
                                .secondary()
                                .small()
                                .disabled(text.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                            ),
                    )
                    .child(self.output.clone()),
            );
        } else {
            // 原版 `.ocr-empty`：72px 取景框线性图标，主色 40% 不透明度居中
            let icon: Hsla = Hsla {
                a: 0.4,
                ..theme::primary()
            };
            body = body.child(
                div()
                    .flex_1()
                    .min_h(px(200.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(common::line_icon_stroke(
                        ToolId::Ocr.icon_path(),
                        72.,
                        icon,
                        1.4,
                    )),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glyph_core::Language;

    #[test]
    fn stats_count_chars_and_newline_split() {
        assert_eq!(stats_line(Language::Zh, ""), "0 字符 · 0 行");
        assert_eq!(stats_line(Language::En, ""), "0 chars · 0 lines");
        assert_eq!(stats_line(Language::Zh, "行一\n行二"), "5 字符 · 2 行");
        // JS 的 split('\n') 把结尾换行算成空行，这里保持一致
        assert_eq!(stats_line(Language::Zh, "abc\n"), "4 字符 · 2 行");
        assert_eq!(stats_line(Language::En, "abc"), "3 chars · 1 lines");
    }

    #[test]
    fn image_extension_whitelist_matches_vue_regex() {
        for ext in ["png", "jpg", "jpeg", "bmp", "webp", "gif", "tif", "tiff"] {
            assert!(common::is_image_ext(ext), "{ext}");
        }
        for ext in ["md", "pdf", "txt", "svg", "ttf", ""] {
            assert!(!common::is_image_ext(ext), "{ext}");
        }
    }

    #[test]
    fn missing_file_wraps_the_path_in_the_vue_prefix() {
        let error = OcrSource::File(PathBuf::from("Z:\\definitely-missing.png"))
            .precheck(Language::Zh)
            .expect_err("path must not exist");
        assert!(error.starts_with("识别失败："), "{error}");
        assert!(error.contains("definitely-missing.png"), "{error}");
    }

    #[test]
    fn clipboard_message_is_not_prefixed() {
        // 剪贴板此刻有没有图片都不影响这条分支的形状：原版这里直接给文案，不加「识别失败」前缀
        let message = tr(Language::Zh, "ocr.noClipboardImg");
        assert_eq!(message, "剪贴板中没有图片");
        assert_eq!(
            tr(Language::En, "ocr.noClipboardImg"),
            "No image in clipboard"
        );
        assert!(!message.starts_with("识别失败"));
    }
}
