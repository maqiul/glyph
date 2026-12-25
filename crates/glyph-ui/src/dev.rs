use std::sync::Arc;
use std::time::Duration;

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use gpui::{
    App, Bounds, ClickEvent, Context, CursorStyle, Element, ElementId, Entity, FocusHandle,
    Focusable, FontWeight, GlobalElementId, InspectorElementId, InteractiveElement, IntoElement,
    LayoutId, MouseButton, ParentElement, Pixels, Render, Style, Styled, Window, div, fill, point,
    prelude::*, px, rgb, size,
};
use gpui_widgets::{
    Button, Checkbox, CodeEditor, CodeLanguage, ImageView, Radio, TextArea, TextInput, ToastItem,
    ToastStack, theme,
};
use image::DynamicImage;
use sha2::Digest;
use similar::TextDiff;

use crate::{common, dev_image, style};
use glyph_core::Settings;
use glyph_core::i18n::tr;
use glyph_services::http;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const BODY_MODES: [&str; 4] = ["none", "form-data", "x-www-form-urlencoded", "raw"];
const RAW_LANGS: [&str; 3] = ["JSON", "Text", "XML"];
const STORE_SCHEMA: u32 = 2;
/// `.dev-tabs` 里的 HTTP 那一格
const HTTP_TAB: usize = 13;
/// 下面三格共用 `extra_input`，原版的 placeholder 各不相同，切标签时要跟着换
const REGEX_TAB: usize = 6;
const JWT_TAB: usize = 7;
const TS_TAB: usize = 12;

/// 选图对话框的两个去向：图片转图标 / 图片转 SVG
#[derive(Clone, Copy)]
enum ImageTarget {
    Icon,
    Svg,
}

impl ImageTarget {
    fn tab(self) -> usize {
        match self {
            ImageTarget::Icon => 16,
            ImageTarget::Svg => 17,
        }
    }
}

#[derive(Default, Clone)]
struct TabSharedState {
    extra_input: String,
    extra_output: String,
    extra_full: String,
    ts_output: String,
    ts_shown: String,
    utility_input: String,
    utility_output: String,
    hash_output: String,
}

/// 一行 key/value，和原版 Params / Headers 表格一致；`enabled` 对应原版逐行勾选框
struct Row {
    enabled: bool,
    key: Entity<TextInput>,
    value: Entity<TextInput>,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct SavedRequest {
    #[serde(default)]
    id: String,
    name: String,
    method: usize,
    url: String,
    params: Vec<(String, String)>,
    #[serde(default)]
    params_on: Vec<bool>,
    headers: Vec<(String, String)>,
    #[serde(default)]
    headers_on: Vec<bool>,
    body_mode: usize,
    #[serde(default)]
    raw_lang: usize,
    body: String,
    #[serde(default)]
    form_data: Vec<(String, String)>,
    #[serde(default)]
    form_on: Vec<bool>,
    #[serde(default)]
    urlencoded: Vec<(String, String)>,
    #[serde(default)]
    url_on: Vec<bool>,
    timeout: u64,
    /// 旧存档没有这个字段；0 时 `body_mode` 还是旧枚举（none/JSON/Text/urlencoded）
    #[serde(default)]
    schema: u32,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct HistoryItem {
    at: i64,
    status: u16,
    ok: bool,
    request: SavedRequest,
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct HttpStore {
    #[serde(default)]
    saved: Vec<SavedRequest>,
    #[serde(default)]
    history: Vec<HistoryItem>,
    #[serde(default)]
    last: Option<SavedRequest>,
}

pub struct DevTool {
    settings: Entity<Settings>,
    focus_handle: FocusHandle,
    tab: usize,
    method: usize,
    http_id: String,
    persist_gen: u64,
    url: Entity<TextInput>,
    req_name: Entity<TextInput>,
    params: Vec<Row>,
    header_rows: Vec<Row>,
    form_rows: Vec<Row>,
    urlencoded_rows: Vec<Row>,
    body: Entity<TextArea>,
    body_mode: usize,
    raw_lang: usize,
    req_tab: usize,
    timeout: Entity<TextInput>,
    response: Entity<TextArea>,
    res_tab: usize,
    pretty: bool,
    last_result: Option<http::HttpResult>,
    saved: Vec<SavedRequest>,
    history: Vec<HistoryItem>,
    list_tab: usize,
    list_search: Entity<TextInput>,
    list_open: bool,
    json_input: Entity<TextArea>,
    json_output: Entity<TextArea>,
    /// 原版 `jsonOut`：折叠只改展示文本，复制和折叠基准都取这份完整内容
    json_full: String,
    /// 上一次「不会冻结界面」的输入内容，粘贴被判为过大且无法折行时回退到它
    json_prev_ok: String,
    /// 原版 `jsondiff` 面板：两份 JSON 的按路径结构对比
    jd_a: Entity<TextArea>,
    jd_b: Entity<TextArea>,
    jd_ignore_order: bool,
    diff_a: Entity<TextArea>,
    diff_b: Entity<TextArea>,
    extra_input: Entity<TextArea>,
    extra_output: Entity<TextArea>,
    jwt_header_out: Entity<TextArea>,
    jwt_payload_out: Entity<TextArea>,
    jwt_header_shown: String,
    jwt_payload_shown: String,
    /// 同上，服务 JSON→TS 的 `tsOut`；输出用的是带行号的代码框 `ts_output`
    extra_full: String,
    ts_output: Entity<TextArea>,
    regex_pattern: Entity<TextInput>,
    regex_flags: Entity<TextInput>,
    utility_input: Entity<TextArea>,
    utility_output: Entity<TextArea>,
    /// 原版哈希结果是 `<input class="dev-line" readonly>`：单行、鼠标框选、等宽
    hash_output: Entity<TextInput>,
    time_input: Entity<TextInput>,
    /// 原版时间戳结果是 `<textarea class="dev-io" readonly>`
    time_output: Entity<TextArea>,
    /// 上次真正写进 `time_output` 的文案，用来在 render 里避免重复写入
    time_shown: String,
    rmb_input: Entity<TextInput>,
    radix_input: Entity<TextInput>,
    fg_hex: Entity<TextInput>,
    bg_hex: Entity<TextInput>,
    color_picker: Option<usize>,
    uuid_count: Entity<TextInput>,
    ts_root: Entity<TextInput>,
    /// 原版 `tsOptNull` / `tsReadonly`：勾上就实时重算，没有生成按钮
    ts_opt_null: bool,
    ts_readonly: bool,
    /// 同上，实时重算后写进 `ts_output` 的文案，避免每次 render 重复写入
    ts_shown: String,
    /// 二维码解码：原版在生成区下面另起一个只读 textarea
    qr_output: Entity<TextArea>,
    /// 图片转图标 / 图片转 SVG 的源图，`Arc` 方便丢给后台线程
    icon_src: Option<Arc<image::RgbaImage>>,
    icon_name: String,
    icon_preview: Option<Arc<gpui::RenderImage>>,
    icon_sizes: Entity<TextInput>,
    icon_status: Option<String>,
    svg_src: Option<Arc<image::RgbaImage>>,
    svg_name: String,
    svg_preview: Option<Arc<gpui::RenderImage>>,
    /// 矢量化结果的位图预览，原版是浏览器渲染的 `data:` SVG，和原图缩略图分开
    svg_render: Option<Arc<gpui::RenderImage>>,
    svg_code: String,
    /// 原版矢量化结果那个 `readonly` 的 `dev-io`
    svg_output: Entity<TextArea>,
    svg_saved: Option<String>,
    svg_max: Entity<TextInput>,
    svg_colors: Entity<TextInput>,
    svg_eps: Entity<TextInput>,
    compare_json: bool,
    radix_base: usize,
    open_select: Option<&'static str>,
    hash_algo: usize,
    http_loading: bool,
    svg_loading: bool,
    tab_state: Vec<TabSharedState>,
    /// 带上面板序号：原版每条 `.dev-err` 是各面板自己的状态，不会跟着别的标签串过来
    error: Option<(usize, String)>,
    toasts: common::TimedToasts,
}

impl DevTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let HttpStore {
            saved,
            history,
            last,
        } = read_store();
        let language = settings.read(cx).language;
        let entity = cx.entity();
        let mut this = Self {
            settings,
            focus_handle: cx.focus_handle(),
            tab: 0,
            method: 0,
            http_id: String::new(),
            persist_gen: 0,
            url: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextInput::new(cx)
                        .monospace()
                        .placeholder(tr(language, "dev.httpUrlPh"))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |this, cx| this.schedule_persist(cx));
                        })
                })
            },
            req_name: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextInput::new(cx)
                        .placeholder(tr(language, "dev.httpNamePh"))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |this, cx| this.schedule_persist(cx));
                        })
                })
            },
            params: vec![
                empty_row_for(0, entity.clone(), cx),
                empty_row_for(0, entity.clone(), cx),
            ],
            header_rows: vec![filled_row_for(
                1,
                "User-Agent".to_string(),
                "Glyph/0.2".to_string(),
                entity.clone(),
                cx,
            )],
            form_rows: vec![empty_row_for(2, entity.clone(), cx)],
            urlencoded_rows: vec![empty_row_for(3, entity.clone(), cx)],
            body: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextArea::new(cx)
                        .placeholder(body_placeholder(0, language))
                        .text_size(12.)
                        .height(px(200.))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |this, cx| this.schedule_persist(cx));
                        })
                })
            },
            body_mode: 0,
            raw_lang: 0,
            req_tab: 0,
            timeout: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextInput::new(cx)
                        .placeholder("30")
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |this, cx| this.schedule_persist(cx));
                        })
                })
            },
            response: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
                    .height(px(260.))
            }),
            res_tab: 0,
            pretty: true,
            last_result: None,
            saved,
            history,
            list_tab: 0,
            list_search: cx
                .new(|cx| TextInput::new(cx).placeholder(tr(language, "dev.httpSearchPh"))),
            list_open: true,
            json_input: {
                // 粘贴大 JSON 时 TextArea 会把整条超长行一次排完版，界面直接冻住（见 MAX_EDITOR_LINE
                // 注释）。on_change 在 replace_text_in_range 内同步触发、下一帧才排版，所以在这里
                // 改写就能赶在排版之前。闭包只有 &mut App，拿不到本实体，且此刻正在借出 TextArea，
                // 故 defer 回 DevTool 处理。
                let host = cx.entity().clone();
                cx.new(move |cx| {
                    CodeEditor::new(cx, CodeLanguage::Json)
                        .placeholder(tr(language, "dev.input"))
                        .height(px(240.))
                        .on_change(move |text, window, cx| {
                            let text = text.to_string();
                            let host = host.clone();
                            window.defer(cx, move |_, cx| {
                                host.update(cx, |this, cx| this.keep_json_input_safe(text, cx));
                            });
                        })
                })
            },
            json_output: cx.new(|cx| {
                // 原版 `<JsonViewer>` 是 CodeMirror `editable(false) + readOnly(true)`：能选中、滚动、复制，不能改
                CodeEditor::new(cx, CodeLanguage::Json)
                    .readonly(true)
                    .placeholder("")
                    .height(px(320.))
            }),
            json_full: String::new(),
            json_prev_ok: String::new(),
            jd_a: cx.new(|cx| {
                TextArea::new(cx)
                    .placeholder(tr(language, "dev.origPh"))
                    .text_size(12.)
                    .height(px(180.))
            }),
            jd_b: cx.new(|cx| {
                TextArea::new(cx)
                    .placeholder(tr(language, "dev.newPh"))
                    .text_size(12.)
                    .height(px(180.))
            }),
            jd_ignore_order: false,
            diff_a: cx.new(|cx| {
                TextArea::new(cx)
                    .placeholder(tr(language, "dev.origPh"))
                    .text_size(12.)
                    .height(px(220.))
            }),
            diff_b: cx.new(|cx| {
                TextArea::new(cx)
                    .placeholder(tr(language, "dev.newPh"))
                    .text_size(12.)
                    .height(px(220.))
            }),
            extra_input: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextArea::new(cx)
                        .placeholder(tr(language, "dev.input"))
                        .text_size(12.)
                        .height(px(200.))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |_, cx| cx.notify());
                        })
                })
            },
            extra_output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
                    .height(px(200.))
            }),
            jwt_header_out: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
                    .height(px(140.))
            }),
            jwt_payload_out: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
                    .height(px(180.))
            }),
            jwt_header_shown: String::new(),
            jwt_payload_shown: String::new(),
            extra_full: String::new(),
            ts_output: cx.new(|cx| {
                CodeEditor::new(cx, CodeLanguage::JavaScript)
                    .readonly(true)
                    .placeholder("")
                    .height(px(320.))
            }),
            regex_pattern: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextInput::new(cx)
                        .placeholder(tr(language, "dev.pattern"))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |_, cx| cx.notify());
                        })
                })
            },
            regex_flags: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    let mut input = TextInput::new(cx)
                        .placeholder(tr(language, "dev.flags"))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |_, cx| cx.notify());
                        });
                    input.set_text_silent("g", cx);
                    input
                })
            },
            utility_input: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextArea::new(cx)
                        .placeholder(tr(language, "dev.text"))
                        .text_size(12.)
                        .height(px(200.))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |_, cx| cx.notify());
                        })
                })
            },
            utility_output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .placeholder(tr(language, "dev.output"))
                    .text_size(12.)
                    .height(px(200.))
            }),
            hash_output: cx.new(|cx| {
                TextInput::new(cx)
                    .readonly(true)
                    .monospace()
                    .placeholder("")
            }),
            time_input: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    TextInput::new(cx)
                        .placeholder(tr(language, "dev.timePh"))
                        .on_change(move |_, _, cx| {
                            entity.update(cx, |_, cx| cx.notify());
                        })
                })
            },
            time_output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .placeholder(tr(language, "dev.output"))
                    .text_size(12.)
                    .height(px(120.))
            }),
            time_shown: String::new(),
            rmb_input: cx.new(|cx| TextInput::new(cx).placeholder("123.45")),
            radix_input: cx.new(|cx| TextInput::new(cx).placeholder("255")),
            fg_hex: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    let mut input =
                        TextInput::new(cx)
                            .placeholder("#0969da")
                            .on_change(move |_, _, cx| {
                                entity.update(cx, |_, cx| cx.notify());
                            });
                    input.set_text_silent("#0969da", cx);
                    input
                })
            },
            bg_hex: {
                let entity = entity.clone();
                cx.new(move |cx| {
                    let mut input =
                        TextInput::new(cx)
                            .placeholder("#ffffff")
                            .on_change(move |_, _, cx| {
                                entity.update(cx, |_, cx| cx.notify());
                            });
                    input.set_text_silent("#ffffff", cx);
                    input
                })
            },
            color_picker: None,
            uuid_count: cx.new(|cx| {
                let mut input = TextInput::new(cx).placeholder("5");
                input.set_text_silent("5", cx);
                input
            }),
            ts_root: cx.new(|cx| TextInput::new(cx).placeholder("Root")),
            ts_opt_null: true,
            ts_readonly: false,
            ts_shown: String::new(),
            qr_output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .placeholder(tr(language, "dev.output"))
                    .text_size(12.)
                    .height(px(120.))
            }),
            icon_src: None,
            icon_name: String::new(),
            icon_preview: None,
            icon_sizes: cx.new(|cx| TextInput::new(cx).placeholder("16,32,48,64,128,256")),
            icon_status: None,
            svg_src: None,
            svg_name: String::new(),
            svg_preview: None,
            svg_render: None,
            svg_code: String::new(),
            svg_output: cx.new(|cx| {
                TextArea::new(cx)
                    .readonly(true)
                    .highlighter(common::solid_output_text())
                    .text_size(12.)
                    .height(px(160.))
            }),
            svg_saved: None,
            svg_max: cx.new(|cx| TextInput::new(cx).placeholder("128")),
            svg_colors: cx.new(|cx| TextInput::new(cx).placeholder("8")),
            svg_eps: cx.new(|cx| TextInput::new(cx).placeholder("1")),
            compare_json: false,
            radix_base: 2,
            open_select: None,
            hash_algo: 2,
            http_loading: false,
            svg_loading: false,
            tab_state: vec![TabSharedState::default(); 18],
            error: None,
            toasts: common::TimedToasts::new(),
        };
        this.http_id = new_request_id();
        if let Some(last) = last {
            this.apply_request(last, cx);
        }
        this
    }

    fn rows_text(&self, rows: &[Row], cx: &gpui::App) -> Vec<(String, String)> {
        rows.iter()
            .filter(|row| row.enabled)
            .map(|row| {
                (
                    row.key.read(cx).text().trim().to_string(),
                    row.value.read(cx).text().to_string(),
                )
            })
            .filter(|(key, _)| !key.is_empty())
            .collect()
    }

    /// 原版把 Params 合进 URL，URL 里已有的同名键保持不动
    fn effective_url(&self, cx: &gpui::App) -> String {
        let base = self.url.read(cx).text().trim().to_string();
        let params = self.rows_text(&self.params, cx);
        if base.is_empty() || params.is_empty() {
            return base;
        }
        let (head, existing) = base.split_once('?').unwrap_or((base.as_str(), ""));
        let taken = existing
            .split('&')
            .filter_map(|pair| pair.split_once('=').map(|(key, _)| key.to_string()))
            .collect::<std::collections::HashSet<_>>();
        let mut pairs = vec![existing.to_string()];
        pairs.extend(
            params
                .into_iter()
                .filter(|(key, _)| !taken.contains(key))
                .map(|(key, value)| {
                    format!(
                        "{}={}",
                        urlencoding::encode(&key),
                        urlencoding::encode(&value)
                    )
                }),
        );
        let query = pairs
            .into_iter()
            .filter(|pair| !pair.is_empty())
            .collect::<Vec<_>>()
            .join("&");
        format!("{head}?{query}")
    }

    fn build_body(&self, cx: &gpui::App) -> (String, Option<String>) {
        let raw = self.body.read(cx).text().to_string();
        let form = self.rows_text(&self.form_rows, cx);
        let urlencoded = self.rows_text(&self.urlencoded_rows, cx);
        let boundary = multipart_boundary();
        request_body(
            self.body_mode,
            self.raw_lang,
            &raw,
            &form,
            &urlencoded,
            &boundary,
        )
    }

    fn timeout_secs(&self, cx: &gpui::App) -> u64 {
        self.timeout
            .read(cx)
            .text()
            .trim()
            .parse::<u64>()
            .unwrap_or(30)
            .clamp(1, 600)
    }

    fn send_request(&mut self, cx: &mut Context<Self>) {
        let method = METHODS[self.method];
        let url = self.effective_url(cx);
        let language = self.settings.read(cx).language;
        if url.is_empty() {
            self.fail_on(HTTP_TAB, tr(language, "dev.httpNeedUrl"));
            cx.notify();
            return;
        }
        let (body, content_type) = self.build_body(cx);
        let timeout = self.timeout_secs(cx);
        let mut headers = self.rows_text(&self.header_rows, cx);
        // 原版固定带一个可识别的 UA，并在有正文时补默认 Content-Type
        if !headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("user-agent"))
        {
            headers.push(("User-Agent".to_string(), "Glyph/0.2".to_string()));
        }
        if let Some(content_type) = content_type
            && !headers
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case("content-type"))
        {
            headers.push(("Content-Type".to_string(), content_type));
        }
        let snapshot = self.snapshot(timeout, cx);
        self.http_loading = true;
        self.error = None;
        self.last_result = None;
        self.res_tab = 0;
        self.response.update(cx, |response, cx| {
            response.set_text_silent(String::new(), cx)
        });
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { http::request(method, &url, &headers, &body, timeout) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.http_loading = false;
                match result {
                    Ok(result) => {
                        this.history.insert(
                            0,
                            HistoryItem {
                                at: chrono::Local::now().timestamp(),
                                status: result.status,
                                ok: result.ok,
                                request: snapshot.clone(),
                            },
                        );
                        this.history.truncate(100);
                        this.res_tab = 0;
                        this.last_result = Some(result);
                        this.render_response(cx);
                        this.persist(cx);
                    }
                    Err(error) => {
                        // 请求回包时用户可能已经切走，错误始终记在 HTTP 那一格
                        this.error = Some((HTTP_TAB, error.to_string()));
                        common::push_toast(this, cx, ToastItem::new(error.to_string()).danger());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 响应区分 Body / Headers 两页，JSON 正文默认美化
    fn render_response(&mut self, cx: &mut Context<Self>) {
        let Some(result) = self.last_result.clone() else {
            return;
        };
        let text = if self.res_tab == 1 {
            result
                .headers
                .iter()
                .map(|(key, value)| format!("{key}: {value}"))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.response_body_text()
        };
        self.response
            .update(cx, |response, cx| response.set_text_silent(text, cx));
    }

    fn response_body_text(&self) -> String {
        let Some(result) = &self.last_result else {
            return String::new();
        };
        let mut body = result.body.clone();
        if self.pretty
            && body.len() < 512_000
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(&body)
        {
            body = serde_json::to_string_pretty(&value).unwrap_or(body);
        }
        body
    }

    fn response_is_json(&self) -> bool {
        let Some(result) = &self.last_result else {
            return false;
        };
        result.headers.iter().any(|(key, value)| {
            key.eq_ignore_ascii_case("content-type") && value.to_ascii_lowercase().contains("json")
        }) || serde_json::from_str::<serde_json::Value>(&result.body).is_ok()
    }

    fn snapshot(&self, timeout: u64, cx: &gpui::App) -> SavedRequest {
        let (params, params_on) = rows_snapshot(&self.params, cx);
        let (headers, headers_on) = rows_snapshot(&self.header_rows, cx);
        let (form_data, form_on) = rows_snapshot(&self.form_rows, cx);
        let (urlencoded, url_on) = rows_snapshot(&self.urlencoded_rows, cx);
        SavedRequest {
            id: self.http_id.clone(),
            name: self.req_name.read(cx).text().trim().to_string(),
            method: self.method,
            url: self.url.read(cx).text().trim().to_string(),
            params,
            params_on,
            headers,
            headers_on,
            body_mode: self.body_mode,
            raw_lang: self.raw_lang,
            body: self.body.read(cx).text().to_string(),
            form_data,
            form_on,
            urlencoded,
            url_on,
            timeout,
            schema: STORE_SCHEMA,
        }
    }

    fn save_req(&mut self, cx: &mut Context<Self>) {
        let url = self.url.read(cx).text().trim().to_string();
        let language = self.settings.read(cx).language;
        if url.is_empty() {
            self.fail(tr(language, "dev.httpNeedUrl"));
            cx.notify();
            return;
        }
        let timeout = self.timeout_secs(cx);
        let mut request = self.snapshot(timeout, cx);
        if request.name.is_empty() {
            let fallback = short_url(&url);
            request.name = if fallback.is_empty() {
                METHODS[self.method].to_string()
            } else {
                fallback
            };
            let name = request.name.clone();
            self.req_name
                .update(cx, |field, cx| field.set_text_silent(name, cx));
        }
        match self.saved.iter_mut().find(|saved| saved.id == request.id) {
            Some(existing) => *existing = request,
            None => {
                if request.id.is_empty() {
                    request.id = new_request_id();
                }
                self.http_id = request.id.clone();
                self.saved.insert(0, request);
            }
        }
        self.list_tab = 0;
        self.persist(cx);
        cx.notify();
    }

    fn schedule_persist(&mut self, cx: &mut Context<Self>) {
        self.persist_gen = self.persist_gen.wrapping_add(1);
        let generation = self.persist_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.persist_gen == generation {
                    this.persist(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn persist(&self, cx: &gpui::App) {
        let Some(path) = store_path() else {
            return;
        };
        let store = HttpStore {
            saved: self.saved.clone(),
            history: self.history.clone(),
            last: Some(self.snapshot(self.timeout_secs(cx), cx)),
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(&store) {
            let _ = std::fs::write(path, text);
        }
    }

    fn apply_request(&mut self, request: SavedRequest, cx: &mut Context<Self>) {
        self.http_id = if request.id.is_empty() {
            new_request_id()
        } else {
            request.id.clone()
        };
        self.method = request.method.min(METHODS.len() - 1);
        self.body_mode = request.body_mode.min(BODY_MODES.len() - 1);
        self.raw_lang = request.raw_lang.min(RAW_LANGS.len() - 1);
        self.url.update(cx, |url, cx| {
            url.set_text_silent(request.url.clone(), cx);
        });
        self.req_name.update(cx, |name, cx| {
            name.set_text_silent(request.name.clone(), cx);
        });
        self.timeout.update(cx, |field, cx| {
            field.set_text_silent(request.timeout.to_string(), cx);
        });
        let language = self.settings.read(cx).language;
        let placeholder = body_placeholder(self.raw_lang, language);
        self.body.update(cx, |body, cx| {
            body.set_text_silent(request.body.clone(), cx);
            body.set_placeholder(placeholder);
        });
        let entity = cx.entity();
        self.params = rows_from_saved(&request.params, &request.params_on, 0, entity.clone(), cx);
        self.header_rows =
            rows_from_saved(&request.headers, &request.headers_on, 1, entity.clone(), cx);
        self.form_rows =
            rows_from_saved(&request.form_data, &request.form_on, 2, entity.clone(), cx);
        self.urlencoded_rows = rows_from_saved(&request.urlencoded, &request.url_on, 3, entity, cx);
        self.last_result = None;
        self.res_tab = 0;
        self.error = None;
        self.response.update(cx, |response, cx| {
            response.set_text_silent(String::new(), cx)
        });
    }

    fn load_req(&mut self, request: SavedRequest, cx: &mut Context<Self>) {
        self.apply_request(request, cx);
        self.persist(cx);
        cx.notify();
    }

    fn new_req(&mut self, cx: &mut Context<Self>) {
        self.load_req(
            SavedRequest {
                id: new_request_id(),
                name: String::new(),
                method: 0,
                url: String::new(),
                params: Vec::new(),
                params_on: Vec::new(),
                headers: vec![("User-Agent".to_string(), "Glyph/0.2".to_string())],
                headers_on: vec![true],
                body_mode: 0,
                raw_lang: 0,
                body: String::new(),
                form_data: Vec::new(),
                form_on: Vec::new(),
                urlencoded: Vec::new(),
                url_on: Vec::new(),
                timeout: 30,
                schema: STORE_SCHEMA,
            },
            cx,
        );
    }

    /// 保证 `json_input` 里不存在超长行：能按 JSON 解析的就无损重排成多行（换行在 JSON 里是空白），
    /// 否则回退到上一次安全的内容并提示，避免 TextArea 整行排版把主线程吃满。
    fn keep_json_input_safe(&mut self, text: String, cx: &mut Context<Self>) {
        if !has_long_line(&text, MAX_EDITOR_LINE) {
            self.json_prev_ok = text;
            return;
        }
        let language = self.settings.read(cx).language;
        let parsed = serde_json::from_str::<serde_json::Value>(&text);
        let pretty = parsed
            .as_ref()
            .ok()
            .and_then(|value| serde_json::to_string_pretty(value).ok());
        let (shown, message, danger) = if parsed.is_err() {
            (
                self.json_prev_ok.clone(),
                tr(language, "dev.jsonTooLarge"),
                true,
            )
        } else if let Some(pretty) = pretty.filter(|pretty| !has_long_line(pretty, MAX_EDITOR_LINE))
        {
            self.json_prev_ok = pretty.clone();
            (pretty, tr(language, "dev.jsonAutoWrapped"), false)
        } else {
            // 能解析却仍然折不下来说明有 base64 之类的超长字段，硬折进字符串里会改坏内容
            (
                self.json_prev_ok.clone(),
                tr(language, "dev.jsonNotWrappable"),
                true,
            )
        };
        self.json_input.update(cx, |view, cx| {
            view.set_text_silent(shown, cx);
            view.set_scroll_offset(px(0.), cx);
        });
        if danger {
            self.fail(message.clone());
        }
        let toast = ToastItem::new(message);
        common::push_toast(self, cx, if danger { toast.danger() } else { toast });
        cx.notify();
    }

    fn transform_json(&mut self, pretty: bool, cx: &mut Context<Self>) {
        let input = self.json_input.read(cx).text().to_string();
        match serde_json::from_str::<serde_json::Value>(&input) {
            Ok(value) => {
                let output = if pretty {
                    serde_json::to_string_pretty(&value)
                } else {
                    serde_json::to_string(&value)
                };
                if let Ok(output) = output {
                    self.json_full = output.clone();
                    write_output(&self.json_output, output, cx);
                    self.error = None;
                }
            }
            // 解析失败时清掉旧结果，否则看起来像改成功了
            Err(error) => {
                write_output(&self.json_output, String::new(), cx);
                self.json_full.clear();
                self.fail(format!("JSON: {error}"));
            }
        }
        cx.notify();
    }

    fn set_extra_output(&mut self, text: String, cx: &mut Context<Self>) {
        // 新版文本一到，原版的 JsonViewer 会重建文档、折叠态自动失效
        self.extra_full = text.clone();
        write_output(&self.extra_output, text, cx);
        self.error = None;
        cx.notify();
    }

    /// 原版 `JsonViewer` 暴露的 `foldAll()` / `unfoldAll()`：折叠只是换一种展示，
    /// 完整文本仍留在 `json_full` / `extra_full` 里供复制和下载。
    fn fold_json(&mut self, folded: bool, cx: &mut Context<Self>) {
        apply_fold(&self.json_output, &self.json_full, folded, cx);
    }

    fn fold_extra(&mut self, folded: bool, cx: &mut Context<Self>) {
        apply_fold(&self.ts_output, &self.extra_full, folded, cx);
    }

    /// 原版每个面板一份 `xxxErr`，错误只在自己那一格里渲染，不会跟着切标签跑
    fn fail(&mut self, text: impl Into<String>) {
        self.fail_on(self.tab, text);
    }

    fn fail_on(&mut self, tab: usize, text: impl Into<String>) {
        self.error = Some((tab, text.into()));
    }

    fn capture_tab_state(&mut self, tab: usize, cx: &gpui::App) {
        let state = TabSharedState {
            extra_input: self.extra_input.read(cx).text().to_string(),
            extra_output: self.extra_output.read(cx).text().to_string(),
            extra_full: self.extra_full.clone(),
            ts_output: self.ts_output.read(cx).text().to_string(),
            ts_shown: self.ts_shown.clone(),
            utility_input: self.utility_input.read(cx).text().to_string(),
            utility_output: self.utility_output.read(cx).text().to_string(),
            hash_output: self.hash_output.read(cx).text().to_string(),
        };
        if let Some(slot) = self.tab_state.get_mut(tab) {
            *slot = state;
        }
    }

    fn restore_tab_state(&mut self, tab: usize, cx: &mut Context<Self>) {
        let Some(state) = self.tab_state.get(tab).cloned() else {
            return;
        };
        self.extra_full = state.extra_full;
        self.ts_shown = state.ts_shown;
        self.extra_input
            .update(cx, |input, cx| input.set_text_silent(state.extra_input, cx));
        self.extra_output.update(cx, |output, cx| {
            output.set_text_silent(state.extra_output, cx)
        });
        self.ts_output
            .update(cx, |output, cx| output.set_text_silent(state.ts_output, cx));
        self.utility_input.update(cx, |input, cx| {
            input.set_text_silent(state.utility_input, cx)
        });
        self.utility_output.update(cx, |output, cx| {
            output.set_text_silent(state.utility_output, cx)
        });
        self.hash_output.update(cx, |output, cx| {
            output.set_text_silent(state.hash_output, cx)
        });
    }

    fn select_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.tab != index {
            self.capture_tab_state(self.tab, cx);
            self.tab = index;
            self.restore_tab_state(index, cx);
        }
        self.open_select = None;
        self.sync_extra_placeholder(cx);
        cx.notify();
    }

    fn tab_error(&self) -> Option<String> {
        self.error
            .as_ref()
            .filter(|(tab, _)| *tab == self.tab)
            .map(|(_, text)| text.clone())
    }

    /// 原版每个面板有自己的输入框和 placeholder，新版 `extra_input` 是几格共用的，切标签时换文案
    fn sync_extra_placeholder(&self, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let placeholder = match self.tab {
            REGEX_TAB => tr(language, "dev.testText"),
            JWT_TAB => "eyJhbGciOi...".into(),
            TS_TAB => tr(language, "dev.jsonPh"),
            _ => tr(language, "dev.input"),
        };
        let height = if self.tab == JWT_TAB {
            px(70.)
        } else {
            px(200.)
        };
        self.extra_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder);
            input.set_height(height, cx);
        });
    }

    fn json_diff(&mut self, cx: &mut Context<Self>) {
        let left = serde_json::from_str::<serde_json::Value>(self.diff_a.read(cx).text());
        let right = serde_json::from_str::<serde_json::Value>(self.diff_b.read(cx).text());
        match (left, right) {
            (Ok(left), Ok(right)) => {
                let mut changes = Vec::new();
                diff_json("$", &left, &right, &mut changes);
                self.set_extra_output(
                    if changes.is_empty() {
                        "No differences".into()
                    } else {
                        changes.join("\n")
                    },
                    cx,
                );
            }
            (Err(error), _) | (_, Err(error)) => self.fail(format!("JSON: {error}")),
        }
        cx.notify();
    }

    fn text_transform(&mut self, action: usize, cx: &mut Context<Self>) {
        let input = self.extra_input.read(cx).text().to_string();
        self.set_extra_output(text_op(&input, action), cx);
    }

    fn set_utility_output(&mut self, text: String, cx: &mut Context<Self>) {
        write_output(&self.utility_output, text.clone(), cx);
        self.hash_output
            .update(cx, |input, cx| input.set_text_silent(text, cx));
        cx.notify();
    }

    fn utility(&mut self, action: usize, cx: &mut Context<Self>) {
        let input = self.utility_input.read(cx).text().to_string();
        let output = match action {
            0 => STANDARD.encode(input.as_bytes()),
            1 => STANDARD
                .decode(&input)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or_else(|| "Invalid Base64".into()),
            2 => urlencoding::encode(&input).into_owned(),
            3 => urlencoding::decode(&input)
                .map(|value| value.into_owned())
                .unwrap_or_else(|_| "Invalid URL encoding".into()),
            4 => input
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            5 => decode_hex(&input)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_else(|error| format!("Invalid hex: {error}")),
            _ => input,
        };
        self.set_utility_output(output, cx);
    }

    fn hash_text(&mut self, cx: &mut Context<Self>) {
        let input = self.utility_input.read(cx).text().to_string();
        let bytes = input.as_bytes();
        let digest = match self.hash_algo {
            0 => format!("{:x}", md5::Md5::digest(bytes)),
            1 => format!("{:x}", sha1::Sha1::digest(bytes)),
            2 => format!("{:x}", sha2::Sha256::digest(bytes)),
            3 => format!("{:x}", sha2::Sha384::digest(bytes)),
            _ => format!("{:x}", sha2::Sha512::digest(bytes)),
        };
        self.set_utility_output(digest, cx);
    }

    /// 原版支持一次生成多个 UUID，单个太少、复制还得再点一次
    fn gen_uuids(&mut self, cx: &mut Context<Self>) {
        let count = self
            .uuid_count
            .read(cx)
            .text()
            .trim()
            .parse::<usize>()
            .unwrap_or(1)
            .clamp(1, 100);
        self.set_utility_output(
            (0..count)
                .map(|_| uuid::Uuid::new_v4().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            cx,
        );
    }

    fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        if glyph_platform::system::copy_text(&text).is_ok() {
            cx.notify();
        }
    }

    fn copy_output(&mut self, utility: bool, cx: &mut Context<Self>) {
        // 折叠态下展示的是省略号，复制要拿折叠前的完整结果
        let text = if utility {
            self.utility_output.read(cx).text().to_string()
        } else {
            self.extra_full.clone()
        };
        self.copy_text(text, cx);
    }

    fn rows_mut(&mut self, kind: usize) -> &mut Vec<Row> {
        match kind {
            0 => &mut self.params,
            1 => &mut self.header_rows,
            2 => &mut self.form_rows,
            _ => &mut self.urlencoded_rows,
        }
    }

    fn add_row(&mut self, kind: usize, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let row = empty_row_for(kind, entity, cx);
        self.rows_mut(kind).push(row);
        self.schedule_persist(cx);
    }

    fn remove_row(&mut self, kind: usize, index: usize, cx: &mut Context<Self>) {
        let rows = self.rows_mut(kind);
        if index < rows.len() {
            drop(rows.remove(index));
        }
        self.schedule_persist(cx);
    }

    fn render_rows(&self, kind: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = match kind {
            0 => &self.params,
            1 => &self.header_rows,
            2 => &self.form_rows,
            _ => &self.urlencoded_rows,
        };
        let language = self.settings.read(cx).language;
        let mut out = div()
            .id(("rows", kind))
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll();
        for (index, row) in rows.iter().enumerate() {
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Checkbox::new("", row.enabled)
                            .id(format!("row-en-{kind}-{index}"))
                            .on_change(cx.listener(move |this, value, _, cx| {
                                if let Some(row) = this.rows_mut(kind).get_mut(index) {
                                    row.enabled = *value;
                                }
                                this.schedule_persist(cx);
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(row.key.clone()))
                    .child(div().flex_1().min_w_0().child(row.value.clone()))
                    .child(Button::new("×").small().danger().on_click(
                        cx.listener(move |this, _, _, cx| this.remove_row(kind, index, cx)),
                    )),
            );
        }
        out.child(
            Button::new(tr(language, "dev.httpAddRow"))
                .small()
                .secondary()
                .on_click(cx.listener(move |this, _, _, cx| this.add_row(kind, cx))),
        )
    }

    fn render_req_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let search = self.list_search.read(cx).text().trim().to_lowercase();
        // 原版 `.http-side`：240px 贴左、`--surface` 底、右侧 1px 描边，纵向三段
        let list = div()
            .id("req-list")
            .w(px(240.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .min_h_0()
            .border_r_1()
            .border_color(theme::border())
            .bg(style::surface())
            .child(
                // 原版 `.side-head{display:flex;gap:2px;padding:8px 8px 0}`：两格等分、上圆角，
                // 选中格用 `--bg` 与下方列表连通
                [
                    tr(language, "dev.httpSavedTab"),
                    tr(language, "dev.httpHistoryTab"),
                ]
                .into_iter()
                .enumerate()
                .fold(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .gap(px(2.))
                        .px(px(8.))
                        .pt(px(8.)),
                    |head, (index, label)| {
                        let selected = index == self.list_tab;
                        let cell = div()
                            .flex_1()
                            .text_center()
                            .py(px(6.))
                            .text_size(px(12.5))
                            .cursor(CursorStyle::PointingHand)
                            .rounded_t(px(6.))
                            .child(label)
                            .id(gpui::ElementId::NamedInteger(
                                "req-list-tab".into(),
                                index as u64,
                            ));
                        let cell = if selected {
                            cell.bg(theme::bg())
                                .text_color(theme::text())
                                .font_weight(FontWeight::SEMIBOLD)
                        } else {
                            cell.text_color(theme::text_secondary())
                                .hover(|cell| cell.bg(style::surface_hover()))
                        };
                        head.child(cell.on_click(cx.listener(move |this, _, _, cx| {
                            this.list_tab = index;
                            cx.notify();
                        })))
                    },
                ),
            )
            .child(
                // 原版 `.side-search`：搜索框 + ＋ 新建图标按钮，底部描边
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .p(px(8.))
                    .border_b_1()
                    .border_color(theme::border())
                    .child(div().flex_1().min_w_0().child(self.list_search.clone()))
                    .child(
                        div()
                            .id("http-new-req")
                            .w(px(30.))
                            .flex_shrink_0()
                            .text_center()
                            .py(px(4.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg())
                            .text_size(px(15.))
                            .cursor(CursorStyle::PointingHand)
                            .child("＋")
                            .hover(|btn| btn.bg(style::surface_hover()))
                            .on_click(cx.listener(|this, _, _, cx| this.new_req(cx))),
                    ),
            );
        // 原版 `.side-list{flex:1;overflow-y:auto;padding:4px}`
        let mut body = div()
            .id("req-items")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(4.))
            .overflow_y_scroll();
        if self.list_tab == 0 {
            let items = self
                .saved
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    search.is_empty()
                        || item.name.to_lowercase().contains(&search)
                        || item.url.to_lowercase().contains(&search)
                })
                .collect::<Vec<_>>();
            if items.is_empty() {
                body = body.child(side_empty(tr(language, "dev.httpNoSaved")));
            }
            for (index, item) in items {
                let request = item.clone();
                // 原版 `.item`：方法列 46px 等宽着色 + 名称省略号 + 悬停出现的 ✕
                body =
                    body.child(
                        div()
                            .id(("saved", index))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .py(px(7.))
                            .rounded(px(6.))
                            .cursor(CursorStyle::PointingHand)
                            .text_size(px(12.5))
                            .text_color(theme::text())
                            .hover(|item| item.bg(style::surface_hover()))
                            .child(method_tag(item.method))
                            .child(div().flex_1().min_w_0().truncate().child(
                                if item.name.is_empty() {
                                    short_url(&item.url)
                                } else {
                                    item.name.clone()
                                },
                            ))
                            .child(
                                div()
                                    .id(("saved-del", index))
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(theme::text_secondary())
                                    .cursor(CursorStyle::PointingHand)
                                    .child("✕")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if index < this.saved.len() {
                                            this.saved.remove(index);
                                            this.persist(cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load_req(request.clone(), cx)
                            })),
                    );
            }
        } else {
            let items = self
                .history
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    if search.is_empty() {
                        return true;
                    }
                    let method = METHODS
                        .get(item.request.method)
                        .copied()
                        .unwrap_or(METHODS[0]);
                    format!("{} {}", method, item.request.url)
                        .to_lowercase()
                        .contains(&search)
                })
                .take(100)
                .collect::<Vec<_>>();
            if items.is_empty() {
                body = body.child(side_empty(tr(language, "dev.httpEmpty")));
            }
            for (index, item) in items {
                let request = item.request.clone();
                body = body.child(
                    div()
                        .id(("history", index))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .cursor(CursorStyle::PointingHand)
                        .text_size(px(12.5))
                        .text_color(theme::text())
                        .hover(|item| item.bg(style::surface_hover()))
                        .child(method_tag(item.request.method))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(short_url(&item.request.url)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(style::MONO)
                                .text_size(px(11.))
                                .text_color(if item.ok {
                                    theme::success()
                                } else {
                                    theme::danger()
                                })
                                .child(if item.status == 0 {
                                    "—".to_string()
                                } else {
                                    item.status.to_string()
                                }),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.load_req(request.clone(), cx)),
                        ),
                );
            }
            // 原版 `.side-clear`
            if !self.history.is_empty() {
                body = body.child(
                    div().flex().flex_shrink_0().p(px(8.)).child(
                        div()
                            .id("http-clear-history")
                            .flex_1()
                            .text_center()
                            .py(px(6.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg())
                            .text_size(px(12.))
                            .text_color(theme::text_secondary())
                            .cursor(CursorStyle::PointingHand)
                            .child(tr(language, "dev.httpClearHistory"))
                            .hover(|btn| btn.bg(style::surface_hover()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history.clear();
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        list.child(body)
    }

    fn render_http(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let status_color = match self.last_result.as_ref().map(|result| result.status) {
            Some(status) if status >= 500 => theme::danger(),
            Some(status) if status >= 400 => theme::warning(),
            Some(status) if status >= 300 => theme::primary(),
            Some(status) if status >= 200 => theme::success(),
            _ => theme::text_secondary(),
        };
        // 原版 `.http-tool` 全出血：左侧 `.http-side`，右侧 `.http-main{padding:12px 16px;gap:10px}`
        let mut panel = div().flex().flex_1().min_h_0().relative();
        if self.list_open {
            panel = panel.child(self.render_req_list(cx));
        }
        panel = panel.child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap(px(10.))
                .px(px(16.))
                .py(px(12.))
                .child(
                    // 原版 `.req-bar`：方法 + URL + 发送 + 保存
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            // 原版 `select.method`：等宽粗体下拉，不是分段控件
                            div().w(px(96.)).flex_shrink_0().child(common::dropdown(
                                "http-method",
                                METHODS,
                                self.method,
                                self.open_select == Some("http-method"),
                                cx,
                                |this, index, cx| {
                                    this.method = index;
                                    this.schedule_persist(cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .on_key_down(cx.listener(
                                    |this, event: &gpui::KeyDownEvent, _, cx| {
                                        if event.keystroke.key == "enter" && !this.http_loading {
                                            this.send_request(cx);
                                        }
                                    },
                                ))
                                .child(self.url.clone()),
                        )
                        .child(
                            Button::new(tr(
                                language,
                                if self.http_loading {
                                    "dev.httpSending"
                                } else {
                                    "dev.httpSend"
                                },
                            ))
                            .primary()
                            .loading(self.http_loading)
                            .disabled(self.http_loading)
                            .on_click(cx.listener(|this, _, _, cx| this.send_request(cx))),
                        )
                        .child(
                            Button::new(tr(language, "dev.httpSave"))
                                .small()
                                .secondary()
                                .on_click(cx.listener(|this, _, _, cx| this.save_req(cx))),
                        ),
                )
                .child(
                    // 原版 `.name-row`：请求名称占满，右侧「超时 [30] 秒」
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(self.req_name.clone()))
                        .child(http_meta(tr(language, "dev.httpTimeout")))
                        .child(div().w(px(56.)).flex_shrink_0().child(self.timeout.clone()))
                        .child(http_meta(tr(language, "dev.httpTimeoutUnit"))),
                )
                .child(
                    // 原版 `.req-body`：描边圆角盒，内部 tabs + 可滚动 pane
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .min_h(px(150.))
                        .max_h(px(300.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(theme::border())
                        .rounded(px(8.))
                        .child({
                            // 原版 `.tabs`：`--surface` 底 + 下边框，选中态是 2px 主色下划线而非蓝标签
                            let filled = |rows: &[Row]| {
                                rows.iter()
                                    .filter(|row| {
                                        row.enabled && !row.key.read(cx).text().trim().is_empty()
                                    })
                                    .count()
                            };
                            let param_count = filled(&self.params);
                            let header_count = filled(&self.header_rows);
                            div()
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(2.))
                                .px(px(8.))
                                .border_b_1()
                                .border_color(theme::border())
                                .bg(style::surface())
                                .child(common::underline_tab(
                                    "req-tab",
                                    0,
                                    div()
                                        .flex()
                                        .items_center()
                                        .child(tr(language, "dev.httpParams"))
                                        .child(http_badge(param_count)),
                                    self.req_tab == 0,
                                    common::SegStyle::bar(),
                                    cx.listener(|this: &mut Self, index, _, cx| {
                                        this.req_tab = *index;
                                        cx.notify();
                                    }),
                                ))
                                .child(common::underline_tab(
                                    "req-tab",
                                    1,
                                    div()
                                        .flex()
                                        .items_center()
                                        .child(tr(language, "dev.httpHeaders"))
                                        .child(http_badge(header_count)),
                                    self.req_tab == 1,
                                    common::SegStyle::bar(),
                                    cx.listener(|this: &mut Self, index, _, cx| {
                                        this.req_tab = *index;
                                        cx.notify();
                                    }),
                                ))
                                .child(common::underline_tab(
                                    "req-tab",
                                    2,
                                    tr(language, "dev.httpBodyTab"),
                                    self.req_tab == 2,
                                    common::SegStyle::bar(),
                                    cx.listener(|this: &mut Self, index, _, cx| {
                                        this.req_tab = *index;
                                        cx.notify();
                                    }),
                                ))
                        })
                        // 原版 `.pane{flex:1;overflow:auto;padding:8px}`
                        .child(
                            div()
                                .id("req-pane")
                                .flex_1()
                                .min_h_0()
                                .p(px(8.))
                                .overflow_y_scroll()
                                .child(match self.req_tab {
                                    0 => self.render_rows(0, cx).into_any_element(),
                                    1 => self.render_rows(1, cx).into_any_element(),
                                    _ => {
                                        // 原版 `.body-modes`：单选组，不是分段控件
                                        let mut modes = div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap(px(14.))
                                            .text_size(px(12.5))
                                            .children(BODY_MODES.into_iter().enumerate().map(
                                                |(index, mode)| {
                                                    Radio::new(mode, self.body_mode == index)
                                                        .on_select(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.body_mode = index;
                                                                this.schedule_persist(cx);
                                                            },
                                                        ))
                                                },
                                            ));
                                        if self.body_mode == 3 {
                                            modes = modes.child(common::seg(
                                                "raw-lang",
                                                RAW_LANGS,
                                                self.raw_lang,
                                                common::SegStyle::compact(),
                                                cx.listener(|this: &mut Self, index, _, cx| {
                                                    this.raw_lang = *index;
                                                    let language = this.settings.read(cx).language;
                                                    let placeholder =
                                                        body_placeholder(*index, language);
                                                    this.body.update(cx, |body, _| {
                                                        body.set_placeholder(placeholder)
                                                    });
                                                    this.schedule_persist(cx);
                                                }),
                                            ));
                                        }
                                        let mut pane = div().flex().flex_col().gap_2().child(modes);
                                        pane = match self.body_mode {
                                            0 => pane.child(hint_notice(tr(
                                                language,
                                                "dev.httpBodyNoneHint",
                                            ))),
                                            1 => pane.child(self.render_rows(2, cx)),
                                            2 => pane.child(self.render_rows(3, cx)),
                                            _ => pane
                                                .child(div().h(px(150.)).child(self.body.clone())),
                                        };
                                        pane.into_any_element()
                                    }
                                }),
                        ),
                )
                // 原版 `.err`：请求区和响应区之间的一条，不占独立高度
                .when_some(self.tab_error(), |panel, error| {
                    panel.child(http_err(error))
                })
                // 原版 `.resp`：上描边分隔，`flex:1` 吃掉剩余高度
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .flex_col()
                        .gap(px(8.))
                        .border_t_1()
                        .border_color(theme::border())
                        .pt(px(8.))
                        .child({
                            // 原版 `.resp-head`：标题 + 状态药丸 + 体积/耗时 + 复制/下载
                            let head = div().flex().items_center().gap_2().child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .child(tr(language, "dev.response")),
                            );
                            match &self.last_result {
                                Some(result) => head
                                    .child(
                                        div()
                                            .rounded(px(4.))
                                            .px(px(8.))
                                            .py(px(2.))
                                            .bg(status_color)
                                            .text_color(style::accent_fg())
                                            .text_size(px(12.))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .flex_shrink_0()
                                            .child(format!(
                                                "{} {}",
                                                result.status, result.status_text
                                            )),
                                    )
                                    .child(http_meta(common::format_bytes(result.size_bytes)))
                                    .child(http_meta(format!("{} ms", result.duration_ms)))
                                    .child(div().flex_1())
                                    .child({
                                        let has_body = self
                                            .last_result
                                            .as_ref()
                                            .is_some_and(|result| !result.body.is_empty());
                                        Button::new(tr(language, "dev.copy"))
                                            .small()
                                            .secondary()
                                            .disabled(!has_body)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let text = this.response_body_text();
                                                this.copy_text(text, cx);
                                            }))
                                    })
                                    .child({
                                        let has_body = self
                                            .last_result
                                            .as_ref()
                                            .is_some_and(|result| !result.body.is_empty());
                                        Button::new(tr(language, "dev.download"))
                                            .small()
                                            .secondary()
                                            .disabled(!has_body)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.download_response(cx)
                                            }))
                                    }),
                                None => head
                                    .child(div().flex_1())
                                    .child(http_meta(tr(language, "dev.httpNoResp"))),
                            }
                        })
                        .when(self.last_result.is_some(), |panel| {
                            let headers = self
                                .last_result
                                .as_ref()
                                .map(|result| result.headers.len())
                                .unwrap_or_default();
                            let is_json = self.last_result.as_ref().is_some_and(|result| {
                                serde_json::from_str::<serde_json::Value>(&result.body).is_ok()
                            });
                            panel.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .child(common::underline_tab(
                                        "resp-tab",
                                        0,
                                        tr(language, "dev.httpRespBody"),
                                        self.res_tab == 0,
                                        common::SegStyle::resp(),
                                        cx.listener(|this: &mut Self, index, _, cx| {
                                            this.res_tab = *index;
                                            this.render_response(cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(common::underline_tab(
                                        "resp-tab",
                                        1,
                                        div()
                                            .flex()
                                            .items_center()
                                            .child(tr(language, "dev.httpRespHeaders"))
                                            .child(http_badge(headers)),
                                        self.res_tab == 1,
                                        common::SegStyle::resp(),
                                        cx.listener(|this: &mut Self, index, _, cx| {
                                            this.res_tab = *index;
                                            this.render_response(cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .when(self.res_tab == 0, |tabs| {
                                        tabs.child(div().flex_1()).child(
                                            // 原版 `.view-toggle`：格式化 / 原始，非 JSON 时格式化不可选
                                            common::seg(
                                                "resp-view",
                                                [
                                                    tr(language, "dev.httpPretty"),
                                                    tr(language, "dev.httpRaw"),
                                                ],
                                                usize::from(self.pretty && is_json),
                                                common::SegStyle::toggle(),
                                                cx.listener(
                                                    move |this: &mut Self, index, _, cx| {
                                                        let pretty = *index == 0;
                                                        if pretty && !is_json
                                                            || this.pretty == pretty
                                                        {
                                                            return;
                                                        }
                                                        this.pretty = pretty;
                                                        this.render_response(cx);
                                                        cx.notify();
                                                    },
                                                ),
                                            ),
                                        )
                                    }),
                            )
                        })
                        .when(
                            self.res_tab == 0
                                && self
                                    .last_result
                                    .as_ref()
                                    .is_some_and(|result| result.truncated),
                            |panel| {
                                panel.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(12.))
                                        .text_color(theme::danger())
                                        .child(format!("⚠ {}", tr(language, "dev.httpTruncated"))),
                                )
                            },
                        )
                        .child(div().flex_1().min_h_0().child(self.response.clone())),
                ),
        );
        // 原版 `.side-toggle`：贴在 aside 右缘、垂直居中的 14×44 把手（`top:50%;translateY(-50%)`）
        panel = panel.child(
            div()
                .absolute()
                .left(px(if self.list_open { 240. } else { 0. }))
                .top(px(0.))
                .bottom(px(0.))
                .w(px(14.))
                .flex()
                .items_center()
                .child(
                    div()
                        .id("http-side-toggle")
                        .w(px(14.))
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_r(px(6.))
                        .border_t_1()
                        .border_r_1()
                        .border_b_1()
                        .border_color(theme::border())
                        .bg(style::surface())
                        .text_size(px(12.))
                        .text_color(theme::text_secondary())
                        .cursor(CursorStyle::PointingHand)
                        .child(if self.list_open { "‹" } else { "›" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.list_open = !this.list_open;
                            cx.notify();
                        })),
                ),
        );
        panel
    }

    fn render_json(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let has_output = !self.json_full.is_empty();
        // 原版 `.dev-panel` 顺序：输入 textarea → 操作行 → 错误 → 输出
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.json_input.clone())
            .child(
                div()
                    .flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new(tr(language, "dev.format"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| this.transform_json(true, cx))),
                    )
                    .child(
                        Button::new(tr(language, "dev.minify"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| this.transform_json(false, cx))),
                    )
                    // 原版 `:disabled="!jsonOut"`：没有结果时后三颗按钮全灰
                    .child(
                        Button::new(tr(language, "dev.copy"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| {
                                // 折叠态下展示的是省略号，复制仍然给完整 JSON
                                let text = this.json_full.clone();
                                this.copy_text(text, cx);
                            })),
                    )
                    .child(
                        Button::new(tr(language, "dev.foldAll"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| this.fold_json(true, cx))),
                    )
                    .child(
                        Button::new(tr(language, "dev.unfoldAll"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| this.fold_json(false, cx))),
                    ),
            )
            .when_some(self.tab_error(), |panel, error| {
                panel.child(invalid_notice(error))
            })
            .child(self.json_output.clone())
    }

    fn jd_transform(&mut self, mode: usize, cx: &mut Context<Self>) {
        let a = jd_transform_text(self.jd_a.read(cx).text(), mode);
        let b = jd_transform_text(self.jd_b.read(cx).text(), mode);
        self.jd_a.update(cx, |view, cx| view.set_text_silent(a, cx));
        self.jd_b.update(cx, |view, cx| view.set_text_silent(b, cx));
        cx.notify();
    }

    fn swap_jd(&mut self, cx: &mut Context<Self>) {
        let left = self.jd_a.read(cx).text().to_string();
        let right = self.jd_b.read(cx).text().to_string();
        self.jd_a
            .update(cx, |view, cx| view.set_text_silent(right, cx));
        self.jd_b
            .update(cx, |view, cx| view.set_text_silent(left, cx));
        cx.notify();
    }

    fn clear_jd(&mut self, cx: &mut Context<Self>) {
        for view in [&self.jd_a, &self.jd_b] {
            view.update(cx, |view, cx| view.set_text_silent(String::new(), cx));
        }
        cx.notify();
    }

    fn render_jsondiff(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let left = self.jd_a.read(cx).text().to_string();
        let right = self.jd_b.read(cx).text().to_string();
        let result = jd_changes(&left, &right, self.jd_ignore_order);
        let (ready, changes, error) = match result {
            Ok(Some(changes)) => (true, changes, None),
            Ok(None) => (false, Vec::new(), None),
            Err(error) => (false, Vec::new(), Some(error)),
        };
        let stats = jd_stats(&changes);
        let report = jd_report(&changes);
        let has_changes = !changes.is_empty();
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                Button::new(tr(language, "dev.format"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.jd_transform(0, cx))),
            )
            .child(
                Button::new(tr(language, "dev.minify"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.jd_transform(1, cx))),
            )
            .child(
                Button::new(tr(language, "dev.jdSortKeys"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.jd_transform(2, cx))),
            )
            .child(
                Checkbox::new(tr(language, "dev.jdIgnoreOrder"), self.jd_ignore_order)
                    .id("dev-jd-ignore-order")
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.jd_ignore_order = *value;
                        cx.notify();
                    })),
            )
            .child(
                Button::new(tr(language, "dev.swap"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.swap_jd(cx))),
            )
            .child(
                Button::new(tr(language, "dev.clear"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.clear_jd(cx))),
            );
        if ready {
            actions = actions.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .font_family(style::MONO)
                    .text_size(px(13.))
                    .child(
                        div()
                            .text_color(theme::success())
                            .child(format!("+{}", stats.0)),
                    )
                    .child(
                        div()
                            .text_color(theme::warning())
                            .child(format!("~{}", stats.1)),
                    )
                    .child(
                        div()
                            .text_color(theme::danger())
                            .child(format!("−{}", stats.2)),
                    ),
            );
        }
        actions = actions.child(
            Button::new(tr(language, "dev.copy"))
                .small()
                .secondary()
                .disabled(!has_changes)
                .on_click(cx.listener(move |this, _, _, cx| this.copy_text(report.clone(), cx))),
        );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(div().flex_1().min_w_0().child(self.jd_a.clone()))
                    .child(div().flex_1().min_w_0().child(self.jd_b.clone())),
            )
            .child(actions);
        if let Some(error) = error {
            panel = panel.child(invalid_notice(error));
        } else if ready && !has_changes {
            panel = panel.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::text_secondary())
                    .child(tr(language, "dev.jdSame")),
            );
        }
        if has_changes {
            let mut list = div()
                .id("jd-result")
                .flex()
                .flex_col()
                .max_h(px(420.))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::border())
                .bg(style::bg())
                .font_family(style::MONO)
                .text_size(px(12.5));
            for change in &changes {
                let (sign, color, bg) = match change.kind {
                    JdKind::Add => ("+", theme::success(), jd_tint(theme::success())),
                    JdKind::Delete => ("−", theme::danger(), jd_tint(theme::danger())),
                    JdKind::Change => ("~", theme::warning(), jd_tint(theme::warning())),
                };
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(10.))
                    .py(px(1.))
                    .overflow_hidden()
                    .bg(bg)
                    .child(
                        div()
                            .w(px(12.))
                            .flex_shrink_0()
                            .text_color(color)
                            .child(sign),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(360.))
                            .truncate()
                            .text_color(theme::primary())
                            .child(change.path.clone()),
                    );
                if let Some(before) = &change.before {
                    row = row.child(
                        div()
                            .flex_shrink_1()
                            .min_w_0()
                            .truncate()
                            .child(before.clone()),
                    );
                }
                if change.kind == JdKind::Change {
                    row = row.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme::text_secondary())
                            .child("→"),
                    );
                }
                if let Some(after) = &change.after {
                    row = row.child(
                        div()
                            .flex_shrink_1()
                            .min_w_0()
                            .truncate()
                            .child(after.clone()),
                    );
                }
                list = list.child(row);
            }
            panel = panel.child(list);
        }
        panel
    }

    fn swap_diff(&mut self, cx: &mut Context<Self>) {
        let left = self.diff_a.read(cx).text().to_string();
        let right = self.diff_b.read(cx).text().to_string();
        self.diff_a
            .update(cx, |view, cx| view.set_text_silent(right, cx));
        self.diff_b
            .update(cx, |view, cx| view.set_text_silent(left, cx));
        cx.notify();
    }

    fn clear_diff(&mut self, cx: &mut Context<Self>) {
        for view in [&self.diff_a, &self.diff_b] {
            view.update(cx, |view, cx| view.set_text_silent(String::new(), cx));
        }
        self.set_extra_output(String::new(), cx);
    }

    fn render_compare(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let left = self.diff_a.read(cx).text().to_string();
        let right = self.diff_b.read(cx).text().to_string();
        let (rows, added, removed) = if self.compare_json {
            (Vec::new(), 0, 0)
        } else {
            text_diff_rows(&left, &right)
        };
        let has_rows = !rows.is_empty();
        let has_output = if self.compare_json {
            !self.extra_full.is_empty()
        } else {
            has_rows
        };
        let mut actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(common::seg(
                "diff-mode",
                [tr(language, "dev.text"), tr(language, "dev.json")],
                usize::from(self.compare_json),
                common::SegStyle::compact(),
                cx.listener(|this: &mut Self, index, _, cx| {
                    this.compare_json = *index == 1;
                    cx.notify();
                }),
            ))
            .child(
                Button::new(tr(language, "dev.swap"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.swap_diff(cx))),
            )
            .child(
                Button::new(tr(language, "dev.clear"))
                    .small()
                    .secondary()
                    .on_click(cx.listener(|this, _, _, cx| this.clear_diff(cx))),
            );
        if self.compare_json {
            actions = actions.child(
                Button::new(tr(language, "dev.diff"))
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.json_diff(cx))),
            );
        } else if has_rows {
            actions = actions.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .font_family(style::MONO)
                    .text_size(px(13.))
                    .child(
                        div()
                            .text_color(theme::success())
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(theme::danger())
                            .child(format!("−{removed}")),
                    ),
            );
        }
        actions = actions.child(
            Button::new(tr(language, "dev.copy"))
                .small()
                .secondary()
                .disabled(!has_output)
                .on_click(cx.listener(|this, _, _, cx| {
                    let text = if this.compare_json {
                        this.extra_full.clone()
                    } else {
                        let left = this.diff_a.read(cx).text().to_string();
                        let right = this.diff_b.read(cx).text().to_string();
                        let (rows, _, _) = text_diff_rows(&left, &right);
                        text_diff_report(&rows)
                    };
                    this.copy_text(text, cx);
                })),
        );
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_4()
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_w_0().child(self.diff_a.clone()))
                    .child(div().flex_1().min_w_0().child(self.diff_b.clone())),
            )
            .child(actions);
        if self.compare_json {
            // 原版 `v-if="jdResult.error"`：紧跟操作行，替掉下面的结果区
            panel = panel
                .when_some(self.tab_error(), |panel, error| {
                    panel.child(invalid_notice(error))
                })
                .child(common::field_label(tr(language, "dev.output")))
                .child(div().flex_1().min_h_0().child(self.extra_output.clone()));
        } else if has_rows {
            // 原版 Diff 面板：行号两列 + 符号 + 文本，按增删着色，实时计算
            let mut list = div()
                .id("text-diff-result")
                .flex()
                .flex_col()
                .max_h(px(420.))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::border())
                .bg(style::bg())
                .font_family(style::MONO)
                .text_size(px(12.5));
            for row in &rows {
                let (sign, color, bg) = match row.tag {
                    DiffTag::Equal => (" ", theme::text_secondary(), None),
                    DiffTag::Add => ("+", theme::success(), Some(jd_tint(theme::success()))),
                    DiffTag::Delete => ("−", theme::danger(), Some(jd_tint(theme::danger()))),
                };
                let mut line = div()
                    .flex()
                    .gap_2()
                    .px(px(10.))
                    .py(px(1.))
                    .when(row.tag == DiffTag::Equal, |line| {
                        line.text_color(theme::text_secondary())
                    })
                    .when_some(bg, |line, bg| line.bg(bg))
                    .child(
                        div()
                            .w(px(28.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(theme::text_secondary())
                            .child(row.an.map(|n| n.to_string()).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .w(px(28.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(theme::text_secondary())
                            .child(row.bn.map(|n| n.to_string()).unwrap_or_default()),
                    )
                    .child(
                        div()
                            .w(px(12.))
                            .flex_shrink_0()
                            .text_color(color)
                            .child(sign),
                    )
                    .child(div().flex_1().min_w_0().whitespace_normal().child(
                        if row.text.is_empty() {
                            " ".to_string()
                        } else {
                            row.text.clone()
                        },
                    ));
                if row.tag == DiffTag::Equal {
                    line = line.opacity(0.75);
                }
                list = list.child(line);
            }
            panel = panel.child(list);
        }
        panel
    }

    fn render_codec(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let actions = ["Base64 ↑", "Base64 ↓", "URL ↑", "URL ↓", "Hex", "Hex ↓"];
        let mut buttons = div().flex().flex_wrap().gap_2();
        for (index, label) in actions.into_iter().enumerate() {
            buttons = buttons.child(
                Button::new(label)
                    .secondary()
                    .on_click(cx.listener(move |this, _, _, cx| this.utility(index, cx))),
            );
        }
        buttons = buttons.child(
            Button::new(tr(language, "dev.copy"))
                .secondary()
                .on_click(cx.listener(|this, _, _, cx| this.copy_output(true, cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.utility_input.clone())
            .child(buttons)
            .child(div().flex_1().min_h_0().child(self.utility_output.clone()))
    }

    fn render_hash(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let algos = ["MD5", "SHA-1", "SHA-256", "SHA-384", "SHA-512"];
        let has_output = !self.utility_output.read(cx).text().is_empty();
        // 原版 `.dev-actions`：每个算法一个 `.btn`，点击即算，没有额外的「生成」
        let mut actions = div().flex().flex_wrap().gap_2();
        for (index, algo) in algos.into_iter().enumerate() {
            actions = actions.child(Button::new(algo).secondary().on_click(cx.listener(
                move |this, _, _, cx| {
                    this.hash_algo = index;
                    this.hash_text(cx);
                },
            )));
        }
        let actions = actions.child(
            Button::new(tr(language, "dev.copy"))
                .secondary()
                .disabled(!has_output)
                .on_click(cx.listener(|this, _, _, cx| this.copy_output(true, cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.utility_input.clone())
            .child(actions)
            .child(self.hash_output.clone())
    }

    fn render_time(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let input = self.time_input.read(cx).text().trim().to_string();
        let shown = format_time_report(&input, language);
        if self.time_shown != shown {
            self.time_shown = shown.clone();
            write_output(&self.time_output, shown, cx);
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(self.time_input.clone()))
                    .child(
                        Button::new(tr(language, "dev.now"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| {
                                let now = chrono::Utc::now().timestamp_millis().to_string();
                                this.time_input
                                    .update(cx, |input, cx| input.set_text_silent(now, cx));
                                cx.notify();
                            })),
                    ),
            )
            .child(self.time_output.clone())
    }

    fn render_uuid(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(common::field_label(tr(language, "dev.count")))
                    .child(div().w(px(120.)).child(self.uuid_count.clone()))
                    .child(
                        Button::new(tr(language, "dev.generate"))
                            .primary()
                            .on_click(cx.listener(|this, _, _, cx| this.gen_uuids(cx))),
                    )
                    .child(
                        Button::new(tr(language, "dev.copy"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| this.copy_output(true, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.utility_output.clone()))
    }

    fn render_color(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let fg = self.fg_hex.read(cx).text().trim().to_string();
        let bg = self.bg_hex.read(cx).text().trim().to_string();
        let picker = self.color_picker;
        let mut panel = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(common::field_label("FG"))
                        .child(div().w(px(140.)).child(self.fg_hex.clone()))
                        .child(color_swatch(0, &fg, picker == Some(0), cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(common::field_label("BG"))
                        .child(div().w(px(140.)).child(self.bg_hex.clone()))
                        .child(color_swatch(1, &bg, picker == Some(1), cx)),
                ),
        );
        if let Some(target) = picker {
            let mut palette = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::border())
                .bg(style::surface())
                .p(px(8.));
            for (row_index, row) in COLOR_PALETTE.chunks(6).enumerate() {
                let mut line = div().flex().gap(px(6.));
                for (col_index, color) in row.iter().enumerate() {
                    let index = row_index * 6 + col_index;
                    line = line.child(color_cell(index, target, color, cx));
                }
                palette = palette.child(line);
            }
            panel = panel.child(palette);
        }
        if let Some((ratio, aa, aa_large, aaa)) = contrast(&fg, &bg) {
            panel = panel.child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::border())
                    .bg(rgb_color(&bg))
                    .text_color(rgb_color(&fg))
                    .p(px(20.))
                    .text_center()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("示例文字 Aa Bb 123 · Sample"),
            );
            let marks = [
                ("WCAG AA (4.5)", aa),
                ("WCAG AA 大字 (3)", aa_large),
                ("WCAG AAA (7)", aaa),
            ];
            panel = panel.child(
                common::panel()
                    .child(labeled_row(
                        tr(language, "dev.contrast"),
                        format!("{ratio:.2}:1"),
                    ))
                    .children(marks.into_iter().map(|(label, pass)| {
                        labeled_row(
                            label.to_string(),
                            if pass { "✅ 通过" } else { "❌ 不通过" },
                        )
                    }))
                    .child(labeled_row("FG RGB", rgb_text(&fg)))
                    .child(labeled_row("BG RGB", rgb_text(&bg))),
            );
        } else {
            panel = panel.child(invalid_notice(
                "请输入合法的 6 位十六进制颜色（如 #0969da）".to_string(),
            ));
        }
        panel
    }

    fn render_rmb(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let input = self.rmb_input.read(cx).text().trim().to_string();
        let amount = if input.is_empty() {
            None
        } else {
            Some(to_rmb_uppercase(&input))
        };
        // 原版顺序：输入行 → 结果框（空值时是提示）→ 示例
        let mut actions = div()
            .flex()
            .gap_2()
            .child(div().flex_1().child(self.rmb_input.clone()));
        let mut result = hint_notice(tr(language, "dev.rmbHint")).into_any_element();
        match &amount {
            Some(Ok(value)) => {
                let text = value.clone();
                actions =
                    actions.child(Button::new(tr(language, "dev.copy")).secondary().on_click(
                        cx.listener(move |this, _, _, cx| this.copy_text(text.clone(), cx)),
                    ));
                result = div()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::border())
                    .bg(style::bg())
                    .text_size(px(18.))
                    .child(value.clone())
                    .into_any_element();
            }
            Some(Err(())) => {
                result = invalid_notice(tr(language, "dev.rmbInvalid")).into_any_element();
            }
            None => {}
        }
        let mut panel = div().flex().flex_col().gap_3();
        panel = panel.child(actions).child(result);
        panel = panel.child(common::field_label(tr(language, "dev.rmbSamples")));
        let mut samples = div().flex().flex_wrap().gap_2();
        for sample in ["123.45", "1000000", "102.05", "0.9", "88888888.88"] {
            samples = samples.child(
                Button::new(sample)
                    .small()
                    .secondary()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let value = sample.to_string();
                        this.rmb_input
                            .update(cx, |input, cx| input.set_text(&value, window, cx));
                    })),
            );
        }
        panel.child(samples)
    }

    fn render_radix(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let input = self.radix_input.read(cx).text().trim().to_string();
        let mut panel = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(div().flex_1().child(self.radix_input.clone()))
                .child(common::field_label(tr(language, "dev.base")))
                // 原版是 `select.dev-num`（80px 下拉），不是分段控件
                .child(div().w(px(80.)).flex_shrink_0().child(common::dropdown(
                    "radix-base",
                    vec!["2", "8", "10", "16"],
                    self.radix_base,
                    self.open_select == Some("radix-base"),
                    cx,
                    |this, index, _| this.radix_base = index,
                ))),
        );
        match (!input.is_empty()).then(|| radix_convert(&input, [2, 8, 10, 16][self.radix_base])) {
            Some(Some((dec, hex, oct, bin))) => {
                panel = panel.child(
                    common::panel()
                        .child(labeled_row(tr(language, "dev.dec"), dec.clone()))
                        .child(labeled_row(tr(language, "dev.hex"), hex.clone()))
                        .child(labeled_row(tr(language, "dev.oct"), oct.clone()))
                        .child(labeled_row(tr(language, "dev.bin"), bin.clone())),
                );
                let values = [dec, hex, oct, bin];
                let labels = [
                    tr(language, "dev.dec"),
                    tr(language, "dev.hex"),
                    tr(language, "dev.oct"),
                    tr(language, "dev.bin"),
                ];
                let mut buttons = div().flex().flex_wrap().gap_2();
                for (label, value) in labels.into_iter().zip(values) {
                    buttons =
                        buttons.child(
                            Button::new(format!("{} {label}", tr(language, "dev.copy")))
                                .small()
                                .secondary()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_text(value.clone(), cx)
                                })),
                        );
                }
                panel = panel.child(buttons);
            }
            Some(None) => panel = panel.child(invalid_notice(tr(language, "dev.invalidNumber"))),
            None => panel = panel.child(hint_notice(tr(language, "dev.output"))),
        }
        panel
    }

    fn render_qr(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let text = self.utility_input.read(cx).text().to_string();
        let decoded = self.qr_output.read(cx).text().to_string();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(common::field_label(tr(language, "dev.qrGen")))
            .child(self.utility_input.clone());
        if !text.is_empty() {
            match DevQr::new(&text, px(280.), 1.0) {
                Ok(qr) => {
                    let copy_text = text.clone();
                    panel = panel.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(theme::border())
                                    .bg(style::bg())
                                    .p(px(6.))
                                    .child(qr),
                            )
                            .child(Button::new(tr(language, "dev.copy")).secondary().on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.copy_text(copy_text.clone(), cx)
                                }),
                            )),
                    );
                }
                Err(error) => panel = panel.child(invalid_notice(error)),
            }
        }
        // 原版 `dev.qrDecode` 一节：选图 → jsQR → 只读 textarea
        panel = panel
            .child(common::field_label(tr(language, "dev.qrDecode")))
            .child(
                div().flex().gap_2().child(
                    Button::new(tr(language, "dev.pickImage"))
                        .secondary()
                        .on_click(cx.listener(|this, _, _, cx| this.pick_qr(cx))),
                ),
            )
            .when_some(self.tab_error(), |this, error| {
                this.child(invalid_notice(error))
            })
            .when(!decoded.is_empty(), |this| {
                this.child(self.qr_output.clone())
            });
        panel
    }

    /// 原版 `onQrFile`：读图 → 解码，识别不到就报 `dev.qrNoCode`
    fn pick_qr(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .add_filter(
                            "Image",
                            &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tiff"],
                        )
                        .pick_file()?;
                    let Ok(image) = image::open(&path) else {
                        return Some(Err(()));
                    };
                    Some(Ok((common::file_name(&path), dev_image::decode_qr(&image))))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                let language = this.settings.read(cx).language;
                match picked {
                    None => {}
                    Some(Err(())) => this.fail_on(9, tr(language, "dev.iconFail")),
                    Some(Ok((_, Some(text)))) => {
                        write_output(&this.qr_output, text, cx);
                    }
                    Some(Ok((_, None))) => this.fail_on(9, tr(language, "dev.qrNoCode")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_icon(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let ready = self.icon_src.is_some();
        let summary = if ready {
            format!(
                "{} · {} × {}",
                self.icon_name,
                self.icon_src.as_ref().map_or(0, |p| p.width()),
                self.icon_src.as_ref().map_or(0, |p| p.height())
            )
        } else {
            String::new()
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.drop_zone(
                "dev-icon-drop",
                self.icon_preview.clone(),
                summary,
                tr(language, "dev.dropImage"),
                cx.listener(|this, _, _, cx| this.pick_image(ImageTarget::Icon, cx)),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(common::field_label(tr(language, "dev.iconSizes")))
                    .child(div().w(px(280.)).child(self.icon_sizes.clone()))
                    .child(
                        Button::new(tr(language, "dev.iconGen"))
                            .primary()
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, _, cx| this.do_icon(cx))),
                    ),
            )
            .when_some(self.icon_status.clone(), |this, status| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(status),
                )
            })
    }

    fn render_svg(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let ready = self.svg_src.is_some();
        let summary = if ready {
            format!(
                "{} · {} × {}",
                self.svg_name,
                self.svg_src.as_ref().map_or(0, |p| p.width()),
                self.svg_src.as_ref().map_or(0, |p| p.height())
            )
        } else {
            String::new()
        };
        let has_code = !self.svg_code.is_empty();
        // 原版没有生成按钮之外的状态文案，矢量化中把按钮置灰并换成 `dev.svgBusy`
        let label = if self.svg_loading {
            tr(language, "dev.svgBusy")
        } else {
            tr(language, "dev.svgGen")
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.drop_zone(
                "dev-svg-drop",
                self.svg_preview.clone(),
                summary,
                tr(language, "dev.dropImage"),
                cx.listener(|this, _, _, cx| this.pick_image(ImageTarget::Svg, cx)),
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(common::field_label(tr(language, "dev.svgMaxDim")))
                    .child(div().w(px(90.)).child(self.svg_max.clone()))
                    .child(common::field_label(tr(language, "dev.svgColors")))
                    .child(div().w(px(70.)).child(self.svg_colors.clone()))
                    .child(common::field_label(tr(language, "dev.svgDetail")))
                    .child(div().w(px(70.)).child(self.svg_eps.clone()))
                    .child(
                        Button::new(label)
                            .primary()
                            .disabled(!ready || self.svg_loading)
                            .on_click(cx.listener(|this, _, _, cx| this.do_svg(cx))),
                    ),
            )
            .when_some(self.tab_error(), |this, error| {
                this.child(invalid_notice(error))
            })
            .when_some(self.svg_render.clone(), |this, preview| {
                this.child(
                    div()
                        .self_center()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::border())
                        .bg(style::bg())
                        .p_2()
                        .child(
                            ImageView::from_render(preview)
                                .fit_contain()
                                .w(px(240.))
                                .h(px(240.)),
                        ),
                )
            })
            .when(has_code, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new(tr(language, "dev.copy")).secondary().on_click(
                            cx.listener(|this, _, _, cx| {
                                let text = this.svg_code.clone();
                                this.copy_text(text, cx);
                            }),
                        ))
                        .child(
                            Button::new(tr(language, "dev.svgDownload"))
                                .secondary()
                                .on_click(cx.listener(|this, _, _, cx| this.download_svg(cx))),
                        ),
                )
            })
            .when_some(self.svg_saved.clone(), |this, saved| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(saved),
                )
            })
            .when(has_code, |this| this.child(self.svg_output.clone()))
    }

    /// 原版 `.dev-drop`：虚线框，没图时给文案，有图时缩略图 + 尺寸说明
    fn drop_zone(
        &self,
        id: &'static str,
        preview: Option<Arc<gpui::RenderImage>>,
        summary: String,
        hint: String,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .w_full()
            .h(px(160.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .rounded(px(10.))
            .border_1()
            .border_color(theme::border())
            .cursor(CursorStyle::PointingHand)
            .hover(|zone| zone.border_color(style::accent_fg()))
            .on_click(on_click)
            .child(match preview {
                Some(image) => div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(ImageView::from_render(image).fit_contain().h(px(110.)))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_secondary())
                            .text_center()
                            .child(summary),
                    )
                    .into_any_element(),
                None => div()
                    .text_size(px(13.))
                    .text_color(theme::text_placeholder())
                    .child(hint)
                    .into_any_element(),
            })
    }

    /// 原版 `.dev-drop` 点击后走 `<input type="file">`，这里换成原生文件对话框
    fn pick_image(&mut self, target: ImageTarget, cx: &mut Context<Self>) {
        self.error = None;
        cx.spawn(async move |entity, cx| {
            // `None` 是用户取消，`Some(Err)` 是选中了文件但读不出来
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .add_filter(
                            "Image",
                            &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tiff"],
                        )
                        .pick_file()?;
                    Some(read_picked_image(path))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.apply_picked_image(target, picked, cx);
            });
        })
        .detach();
    }

    fn apply_picked_image(
        &mut self,
        target: ImageTarget,
        picked: Option<Result<(String, image::RgbaImage), ()>>,
        cx: &mut Context<Self>,
    ) {
        let Some(picked) = picked else {
            return;
        };
        let language = self.settings.read(cx).language;
        let Ok((name, pixels)) = picked else {
            self.fail_on(target.tab(), tr(language, "dev.iconFail"));
            cx.notify();
            return;
        };
        let size = format!("{} × {}", pixels.width(), pixels.height());
        let render = common::render_image(pixels.clone());
        let pixels = Some(Arc::new(pixels));
        match target {
            ImageTarget::Icon => {
                self.icon_src = pixels;
                self.icon_name = name;
                self.icon_preview = Some(render);
                self.icon_status = Some(size);
            }
            ImageTarget::Svg => {
                self.svg_src = pixels;
                self.svg_name = name;
                self.svg_preview = Some(render);
                self.svg_render = None;
                self.svg_code.clear();
                self.svg_saved = None;
                write_output(&self.svg_output, String::new(), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn drop_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        let target = match self.tab {
            16 => ImageTarget::Icon,
            17 => ImageTarget::Svg,
            _ => return,
        };
        self.error = None;
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { Some(read_picked_image(path)) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.apply_picked_image(target, picked, cx);
            });
        })
        .detach();
    }

    /// 原版 `doIcon`：算好各档位 PNG、拼 ICO，再弹保存框
    fn do_icon(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self.icon_src.clone() else {
            return;
        };
        let sizes = self.icon_sizes.read(cx).text().to_string();
        let name = self.icon_name.clone();
        self.error = None;
        let sizes = dev_image::parse_sizes(&sizes);
        if sizes.is_empty() {
            let language = self.settings.read(cx).language;
            self.fail_on(16, tr(language, "dev.noSizes"));
            cx.notify();
            return;
        }
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let entries =
                        dev_image::icon_entries(&DynamicImage::from((*src).clone()), &sizes);
                    let shown = entries
                        .iter()
                        .map(|(size, _)| size.to_string())
                        .collect::<Vec<_>>()
                        .join("/");
                    let bytes = dev_image::build_ico(&entries);
                    let path = rfd::FileDialog::new()
                        .add_filter("ICO", &["ico"])
                        .set_file_name(format!("{}.ico", stem(&name)))
                        .save_file()?;
                    if std::fs::write(&path, &bytes).is_err() {
                        return Some(Err(()));
                    }
                    Some(Ok((path.display().to_string(), entries.len(), shown)))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                let language = this.settings.read(cx).language;
                match result {
                    Some(Ok((out, n, shown))) => {
                        this.icon_status = Some(
                            tr(language, "dev.iconSaved")
                                .replace("{n}", &n.to_string())
                                .replace("{sizes}", &shown)
                                .replace("{out}", &out),
                        );
                    }
                    Some(Err(())) => this.fail_on(16, tr(language, "dev.writeFail")),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 原版 `doSvg`：矢量化跑在后台线程，按钮期间显示 `dev.svgBusy`
    fn do_svg(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self.svg_src.clone() else {
            return;
        };
        let max_dim = number(self.svg_max.read(cx).text(), 128.0).clamp(32.0, 400.0) as u32;
        let colors = number(self.svg_colors.read(cx).text(), 8.0).clamp(2.0, 24.0) as usize;
        let eps = number(self.svg_eps.read(cx).text(), 1.0).clamp(0.0, 5.0);
        self.error = None;
        self.svg_loading = true;
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    dev_image::vectorize_with_preview(
                        &DynamicImage::from((*src).clone()),
                        max_dim,
                        colors,
                        eps,
                    )
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.svg_loading = false;
                let language = this.settings.read(cx).language;
                match result {
                    Ok((code, preview)) => {
                        this.svg_render = Some(common::render_image(preview));
                        this.svg_code = code.clone();
                        write_output(&this.svg_output, code, cx);
                    }
                    Err(_) => this.fail_on(17, tr(language, "dev.svgFail")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn download_svg(&mut self, cx: &mut Context<Self>) {
        let text = self.svg_code.clone();
        if text.is_empty() {
            return;
        }
        let name = self.svg_name.clone();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let path = rfd::FileDialog::new()
                        .add_filter("SVG", &["svg"])
                        .set_file_name(format!("{}.svg", stem(&name)))
                        .save_file()?;
                    if std::fs::write(&path, &text).is_err() {
                        return Some(Err(()));
                    }
                    Some(Ok(path.display().to_string()))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                let language = this.settings.read(cx).language;
                match result {
                    Some(Ok(out)) => {
                        this.svg_saved = Some(tr(language, "dev.svgSaved").replace("{out}", &out));
                    }
                    Some(Err(())) => this.fail_on(17, tr(language, "dev.writeFail")),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_regex(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let pattern = self.regex_pattern.read(cx).text().to_string();
        let flags = self.regex_flags.read(cx).text().to_string();
        let text = self.extra_input.read(cx).text().to_string();
        let report = regex_report(&pattern, &text, &flags);
        let panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(self.regex_pattern.clone()))
                    .child(
                        div()
                            .w(px(70.))
                            .flex_shrink_0()
                            .child(self.regex_flags.clone()),
                    ),
            )
            .child(common::field_label(tr(language, "dev.testText")))
            .child(self.extra_input.clone());
        match report {
            Ok(_) if pattern.is_empty() => panel,
            Ok(matches) => {
                let mut list = div().flex().flex_col().gap_1();
                for (index, found) in matches.iter().enumerate() {
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(format!("{}. {found}", index + 1)),
                    );
                }
                panel.child(
                    common::panel()
                        .child(common::field_label(format!(
                            "{}: {}",
                            tr(language, "dev.matches"),
                            matches.len()
                        )))
                        .child(list),
                )
            }
            Err(error) => panel.child(invalid_notice(format!(
                "{}: {error}",
                tr(language, "dev.invalidRegex")
            ))),
        }
    }

    fn render_jwt(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let token = self.extra_input.read(cx).text().trim().to_string();
        let parsed = jwt_parts(&token, chrono::Local::now().timestamp(), language);
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.extra_input.clone());
        match parsed {
            Ok(Some(parts)) => {
                if self.jwt_header_shown != parts.header {
                    self.jwt_header_shown = parts.header.clone();
                    write_output(&self.jwt_header_out, parts.header, cx);
                }
                if self.jwt_payload_shown != parts.payload {
                    self.jwt_payload_shown = parts.payload.clone();
                    write_output(&self.jwt_payload_out, parts.payload, cx);
                }
                let mut payload_head = div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(common::section_head("PAYLOAD"));
                if let Some(exp_info) = parts.exp_info {
                    payload_head = payload_head.child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::primary())
                            .child(format!("· exp: {exp_info}")),
                    );
                }
                panel = panel
                    .child(common::section_head("HEADER"))
                    .child(self.jwt_header_out.clone())
                    .child(payload_head)
                    .child(self.jwt_payload_out.clone());
            }
            Ok(None) => {
                self.jwt_header_shown.clear();
                self.jwt_payload_shown.clear();
            }
            Err(error) => {
                self.jwt_header_shown.clear();
                self.jwt_payload_shown.clear();
                panel = panel.child(invalid_notice(error));
            }
        }
        panel
    }

    fn render_text(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        let keys = [
            "dev.upper",
            "dev.lower",
            "dev.capitalize",
            "dev.trimLines",
            "dev.dropEmpty",
            "dev.dedup",
            "dev.sortAsc",
            "dev.sortDesc",
            "dev.reverse",
        ];
        let input = self.extra_input.read(cx).text().to_string();
        let line_count = if input.is_empty() {
            0
        } else {
            input.split('\n').count()
        };
        let stats = tr(language, "dev.stats")
            .replace("{chars}", &input.chars().count().to_string())
            .replace("{words}", &input.split_whitespace().count().to_string())
            .replace("{lines}", &line_count.to_string())
            .replace("{bytes}", &input.len().to_string());
        let mut buttons = div().flex().flex_wrap().gap_2();
        for (index, key) in keys.into_iter().enumerate() {
            buttons = buttons.child(
                Button::new(tr(language, key))
                    .small()
                    .secondary()
                    .on_click(cx.listener(move |this, _, _, cx| this.text_transform(index, cx))),
            );
        }
        buttons = buttons.child(
            Button::new(tr(language, "dev.copy"))
                .small()
                .secondary()
                .on_click(cx.listener(|this, _, _, cx| this.copy_output(false, cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.extra_input.clone())
            .child(buttons)
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(stats),
            )
            .child(common::field_label(tr(language, "dev.output")))
            .child(div().flex_1().min_h_0().child(self.extra_output.clone()))
    }

    fn render_json_ts(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let language = self.settings.read(cx).language;
        // 原版 `tsResult` 是 computed：输入、根名、两个勾选任一变化都实时重算，没有生成按钮
        let input = self.extra_input.read(cx).text().to_string();
        let root = self.ts_root.read(cx).text().to_string();
        let code = match ts_types(&input, &root, self.ts_opt_null, self.ts_readonly) {
            Ok(code) => code,
            Err(error) => {
                self.fail(error);
                String::new()
            }
        };
        if self.ts_shown != code {
            self.ts_shown = code.clone();
            self.extra_full = code.clone();
            write_output(&self.ts_output, code, cx);
        }
        let has_output = !self.extra_full.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.extra_input.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(common::field_label(tr(language, "dev.rootName")))
                    .child(div().w(px(160.)).child(self.ts_root.clone()))
                    .child(
                        Checkbox::new(tr(language, "dev.optNull"), self.ts_opt_null)
                            .id("dev-ts-opt-null")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.ts_opt_null = *value;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("readonly", self.ts_readonly)
                            .id("dev-ts-readonly")
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.ts_readonly = *value;
                                cx.notify();
                            })),
                    )
                    // 原版 `:disabled="!tsOut"`：没有结果时四颗按钮全是灰的
                    .child(
                        Button::new(tr(language, "dev.copy"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_output(false, cx))),
                    )
                    .child(
                        Button::new(tr(language, "dev.download"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.download_output(".ts", cx)),
                            ),
                    )
                    .child(
                        Button::new(tr(language, "dev.foldAll"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| this.fold_extra(true, cx))),
                    )
                    .child(
                        Button::new(tr(language, "dev.unfoldAll"))
                            .secondary()
                            .disabled(!has_output)
                            .on_click(cx.listener(|this, _, _, cx| this.fold_extra(false, cx))),
                    ),
            )
            .when_some(self.tab_error(), |panel, error| {
                panel.child(invalid_notice(error))
            })
            // 原版这里就是 `.json-out`：没有小标题，只读代码框自带行号
            .child(self.ts_output.clone())
    }

    /// 输出框是 disabled 的，用户拿不到内容时只能靠复制/下载两条路
    fn download_response(&mut self, cx: &mut Context<Self>) {
        let text = self.response_body_text();
        if text.is_empty() {
            return;
        }
        let file_name = if self.response_is_json() {
            "response.json"
        } else {
            "response.txt"
        };
        cx.spawn(async move |_entity, cx| {
            cx.background_executor()
                .spawn(async move {
                    if let Some(path) = rfd::FileDialog::new().set_file_name(file_name).save_file()
                    {
                        let _ = std::fs::write(&path, &text);
                    }
                })
                .await;
        })
        .detach();
    }

    fn download_output(&mut self, suffix: &str, cx: &mut Context<Self>) {
        // 折叠后的省略号不能落到文件里，下载同样取完整结果
        let text = self.extra_full.clone();
        if text.is_empty() {
            return;
        }
        let root = self.ts_root.read(cx).text().trim().to_string();
        let file_name = if root.is_empty() {
            format!("types{suffix}")
        } else {
            format!("{root}{suffix}")
        };
        cx.spawn(async move |_entity, cx| {
            cx.background_executor()
                .spawn(async move {
                    if let Some(path) = rfd::FileDialog::new().set_file_name(&file_name).save_file()
                    {
                        let _ = std::fs::write(&path, &text);
                    }
                })
                .await;
        })
        .detach();
    }
}

impl Focusable for DevTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl common::DropdownHost for DevTool {
    fn set_open_select(&mut self, id: Option<&'static str>) {
        self.open_select = id;
    }
}

impl DevTool {
    /// `.dev-tabs`：浅灰标签条 + 选中项实色主色胶囊
    fn render_tabs(&mut self, labels: &[String], cx: &mut Context<Self>) -> gpui::Div {
        let mut bar = common::tab_bar(2., 14., 8.);
        for (index, label) in labels.iter().enumerate() {
            let pill = common::tab_pill(
                ElementId::Name(format!("dev-tab-{index}").into()),
                label.clone(),
                index == self.tab,
                14.,
                6.,
            );
            bar = bar.child(pill.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.select_tab(index, cx);
                }),
            ));
        }
        bar
    }
}

impl Render for DevTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let tabs = [
            "dev.json",
            "dev.jsondiff",
            "dev.codec",
            "dev.hash",
            "dev.time",
            "dev.uuid",
            "dev.regex",
            "dev.jwt",
            "dev.color",
            "dev.qr",
            "dev.text",
            "dev.diff",
            "dev.json2ts",
            "dev.http",
            "dev.rmb",
            "dev.radix",
            "dev.icon",
            "dev.svg",
        ]
        .into_iter()
        .map(|key| tr(language, key))
        .collect::<Vec<_>>();
        let mut root = div()
            // ToastStack 是 deferred + absolute，需要一个 relative 根来锚定，否则浮层无定位上下文而不可见
            .id("dev-root")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .child(self.render_tabs(&tabs, cx));
        // 原版 `.http-tool` 是通栏布局，`.dev-body` 的 18/22 内边距会让 aside 贴不到边
        let http = self.tab == HTTP_TAB;
        let mut body = div()
            .id("dev-body")
            .flex_1()
            .min_h_0()
            // 原版 `.dev-body{padding:18px 22px}`，面板本身不再留白
            .when(!http, |body| {
                body.overflow_y_scroll().px(px(22.)).py(px(18.))
            })
            // `.http-tool{height:100%}`：只有通栏面板需要纵向 flex 让子项撑满
            .when(http, |body| body.flex().flex_col());
        body = body.child(match self.tab {
            0 => self.render_json(cx).into_any_element(),
            1 => self.render_jsondiff(cx).into_any_element(),
            2 => self.render_codec(cx).into_any_element(),
            3 => self.render_hash(cx).into_any_element(),
            4 => self.render_time(cx).into_any_element(),
            5 => self.render_uuid(cx).into_any_element(),
            6 => self.render_regex(cx).into_any_element(),
            7 => self.render_jwt(cx).into_any_element(),
            8 => self.render_color(cx).into_any_element(),
            9 => self.render_qr(cx).into_any_element(),
            10 => self.render_text(cx).into_any_element(),
            11 => self.render_compare(cx).into_any_element(),
            12 => self.render_json_ts(cx).into_any_element(),
            13 => self.render_http(cx).into_any_element(),
            14 => self.render_rmb(cx).into_any_element(),
            15 => self.render_radix(cx).into_any_element(),
            16 => self.render_icon(cx).into_any_element(),
            _ => self.render_svg(cx).into_any_element(),
        });
        root = root.child(body);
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

impl common::ToastHost for DevTool {
    fn toasts_mut(&mut self) -> &mut common::TimedToasts {
        &mut self.toasts
    }
}

struct DevQr {
    matrix: Vec<bool>,
    modules: usize,
    size: Pixels,
    margin: f32,
}

impl DevQr {
    fn new(text: &str, size: Pixels, margin: f32) -> Result<Self, String> {
        let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M)
            .map_err(|error| error.to_string())?;
        let modules = code.width();
        let matrix = code
            .to_colors()
            .into_iter()
            .map(|color| color == qrcode::Color::Dark)
            .collect();
        Ok(Self {
            matrix,
            modules,
            size,
            margin,
        })
    }
}

impl IntoElement for DevQr {
    type Element = DevQrElement;

    fn into_element(self) -> Self::Element {
        DevQrElement { qr: self }
    }
}

struct DevQrElement {
    qr: DevQr,
}

impl Element for DevQrElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = self.qr.size.into();
        style.size.height = self.qr.size.into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        window.paint_quad(fill(bounds, rgb(0xffffff)));
        let total = self.qr.modules as f32 + self.qr.margin * 2.0;
        if total <= 0.0 {
            return;
        }
        let tile = self.qr.size.as_f32() / total;
        let left = bounds.left().as_f32() + tile * self.qr.margin;
        let top = bounds.top().as_f32() + tile * self.qr.margin;
        for row in 0..self.qr.modules {
            for col in 0..self.qr.modules {
                if !self.qr.matrix[row * self.qr.modules + col] {
                    continue;
                }
                let cell = Bounds::new(
                    point(px(left + tile * col as f32), px(top + tile * row as f32)),
                    size(px(tile), px(tile)),
                );
                window.paint_quad(fill(cell, rgb(0x000000)));
            }
        }
    }
}

fn row_placeholders(kind: usize) -> (&'static str, &'static str) {
    if kind >= 2 {
        ("field", "value")
    } else {
        ("key", "value")
    }
}

fn empty_row_for(kind: usize, entity: Entity<DevTool>, cx: &mut gpui::App) -> Row {
    let (key_hint, value_hint) = row_placeholders(kind);
    let key_entity = entity.clone();
    let value_entity = entity;
    Row {
        enabled: true,
        key: cx.new(move |cx| {
            let entity = key_entity;
            TextInput::new(cx)
                .placeholder(key_hint)
                .on_change(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.schedule_persist(cx));
                })
        }),
        value: cx.new(move |cx| {
            let entity = value_entity;
            TextInput::new(cx)
                .placeholder(value_hint)
                .on_change(move |_, _, cx| {
                    entity.update(cx, |this, cx| this.schedule_persist(cx));
                })
        }),
    }
}

fn filled_row_for(
    kind: usize,
    key: String,
    value: String,
    entity: Entity<DevTool>,
    cx: &mut gpui::App,
) -> Row {
    let row = empty_row_for(kind, entity, cx);
    row.key.update(cx, |field, cx| {
        field.set_text_silent(key, cx);
    });
    row.value.update(cx, |field, cx| {
        field.set_text_silent(value, cx);
    });
    row
}

fn rows_from_saved(
    pairs: &[(String, String)],
    enabled: &[bool],
    kind: usize,
    entity: Entity<DevTool>,
    cx: &mut gpui::App,
) -> Vec<Row> {
    if pairs.is_empty() {
        return vec![empty_row_for(kind, entity, cx)];
    }
    pairs
        .iter()
        .enumerate()
        .map(|(index, (key, value))| {
            let mut row = filled_row_for(kind, key.clone(), value.clone(), entity.clone(), cx);
            row.enabled = enabled.get(index).copied().unwrap_or(true);
            row
        })
        .collect()
}

fn read_picked_image(path: std::path::PathBuf) -> Result<(String, image::RgbaImage), ()> {
    let pixels = image::open(&path).map_err(|_| ())?.to_rgba8();
    Ok((common::file_name(&path), pixels))
}

fn new_request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn rows_snapshot(rows: &[Row], cx: &gpui::App) -> (Vec<(String, String)>, Vec<bool>) {
    let mut pairs = Vec::new();
    let mut enabled = Vec::new();
    for row in rows {
        let key = row.key.read(cx).text().trim().to_string();
        let value = row.value.read(cx).text().to_string();
        if key.is_empty() && value.is_empty() {
            continue;
        }
        pairs.push((key, value));
        enabled.push(row.enabled);
    }
    (pairs, enabled)
}

/// 原版把已保存请求和历史写进 dev.glyph.reader 目录下的 http-tool.json
fn store_path() -> Option<std::path::PathBuf> {
    dirs::config_dir()
        .map(|dir| dir.join("dev.glyph.reader").join("http-tool.json"))
        .filter(|path| path.parent().is_some())
}

fn normalize_request(request: &mut SavedRequest) {
    if request.id.is_empty() {
        request.id = new_request_id();
    }
    if request.schema >= STORE_SCHEMA {
        return;
    }
    // 旧版的 body_mode 是 none/JSON/Text/x-www-form-urlencoded；新版改成
    // none/form-data/x-www-form-urlencoded/raw（raw 另有 JSON/Text/XML）
    match request.body_mode {
        1 => {
            request.body_mode = 3;
            request.raw_lang = 0;
        }
        2 => {
            request.body_mode = 3;
            request.raw_lang = 1;
        }
        3 => {
            request.body_mode = 2;
            let pairs = request
                .body
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (
                        urlencoding::decode(key)
                            .map(|text| text.into_owned())
                            .unwrap_or_else(|_| key.to_string()),
                        urlencoding::decode(value)
                            .map(|text| text.into_owned())
                            .unwrap_or_else(|_| value.to_string()),
                    )
                })
                .collect::<Vec<_>>();
            request.urlencoded = pairs;
            request.body.clear();
        }
        _ => request.body_mode = 0,
    }
    let fill = |flags: &mut Vec<bool>, len: usize| {
        if flags.len() < len {
            flags.resize(len, true);
        }
    };
    fill(&mut request.params_on, request.params.len());
    fill(&mut request.headers_on, request.headers.len());
    fill(&mut request.form_on, request.form_data.len());
    fill(&mut request.url_on, request.urlencoded.len());
    request.raw_lang = request.raw_lang.min(RAW_LANGS.len() - 1);
    request.schema = STORE_SCHEMA;
}

fn read_store() -> HttpStore {
    let mut store = store_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<HttpStore>(&text).ok())
        .unwrap_or_default();
    for request in &mut store.saved {
        normalize_request(request);
    }
    for item in &mut store.history {
        normalize_request(&mut item.request);
    }
    if let Some(request) = &mut store.last {
        normalize_request(request);
    }
    store
}

fn short_url(url: &str) -> String {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    // 原版 `new URL()` 只取 hostname + pathname，query / hash 都不进列表
    let path = stripped.split(['?', '#']).next().unwrap_or(stripped);
    path.trim_end_matches('/').to_string()
}

fn diff_json(
    path: &str,
    left: &serde_json::Value,
    right: &serde_json::Value,
    output: &mut Vec<String>,
) {
    match (left, right) {
        (serde_json::Value::Object(left), serde_json::Value::Object(right)) => {
            let keys = left
                .keys()
                .chain(right.keys())
                .collect::<std::collections::BTreeSet<_>>();
            for key in keys {
                let child_path = format!("{path}.{key}");
                match (left.get(key), right.get(key)) {
                    (Some(left), Some(right)) => diff_json(&child_path, left, right, output),
                    (None, Some(value)) => output.push(format!("+ {child_path} = {value}")),
                    (Some(value), None) => output.push(format!("- {child_path} = {value}")),
                    (None, None) => {}
                }
            }
        }
        (serde_json::Value::Array(left), serde_json::Value::Array(right)) => {
            let count = left.len().max(right.len());
            for index in 0..count {
                let child_path = format!("{path}[{index}]");
                match (left.get(index), right.get(index)) {
                    (Some(left), Some(right)) => diff_json(&child_path, left, right, output),
                    (None, Some(value)) => output.push(format!("+ {child_path} = {value}")),
                    (Some(value), None) => output.push(format!("- {child_path} = {value}")),
                    (None, None) => {}
                }
            }
        }
        _ if left != right => output.push(format!("~ {path}: {left} → {right}")),
        _ => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JdKind {
    Add,
    Delete,
    Change,
}

struct JdChange {
    path: String,
    kind: JdKind,
    before: Option<String>,
    after: Option<String>,
}

fn jd_type(value: &serde_json::Value) -> u8 {
    match value {
        serde_json::Value::Null => 0,
        serde_json::Value::Bool(_) => 1,
        serde_json::Value::Number(_) => 2,
        serde_json::Value::String(_) => 3,
        serde_json::Value::Array(_) => 4,
        serde_json::Value::Object(_) => 5,
    }
}

fn jd_preview(value: &serde_json::Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    if text.chars().count() > 120 {
        let mut out: String = text.chars().take(120).collect();
        out.push('…');
        out
    } else {
        text
    }
}

fn jd_path(base: &str, key: &str) -> String {
    let valid = key.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
    if valid {
        format!("{base}.{key}")
    } else {
        let quoted = serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""));
        format!("{base}[{quoted}]")
    }
}

/// 键排序后的紧凑序列化，用来在忽略数组顺序时比较元素是否等价
fn jd_canon(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Array(items) => {
            let parts = items.iter().map(jd_canon).collect::<Vec<_>>();
            format!("[{}]", parts.join(","))
        }
        serde_json::Value::Object(object) => {
            let mut keys = object.keys().collect::<Vec<_>>();
            keys.sort();
            let parts = keys
                .into_iter()
                .filter_map(|key| {
                    object.get(key).map(|value| {
                        format!(
                            "{}:{}",
                            serde_json::to_string(key).unwrap_or_default(),
                            jd_canon(value)
                        )
                    })
                })
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".into()),
    }
}

fn jd_walk(
    a: &serde_json::Value,
    b: &serde_json::Value,
    path: &str,
    out: &mut Vec<JdChange>,
    ignore_order: bool,
) {
    if jd_type(a) != jd_type(b) {
        out.push(JdChange {
            path: path.to_string(),
            kind: JdKind::Change,
            before: Some(jd_preview(a)),
            after: Some(jd_preview(b)),
        });
        return;
    }
    match (a, b) {
        (serde_json::Value::Array(left), serde_json::Value::Array(right)) => {
            if ignore_order {
                let mut pool: Vec<(String, serde_json::Value, usize)> = Vec::new();
                for item in left {
                    let key = jd_canon(item);
                    if let Some(hit) = pool.iter_mut().find(|(existing, _, _)| *existing == key) {
                        hit.2 += 1;
                    } else {
                        pool.push((key, item.clone(), 1));
                    }
                }
                for item in right {
                    let key = jd_canon(item);
                    if let Some(hit) = pool
                        .iter_mut()
                        .find(|(existing, _, count)| *existing == key && *count > 0)
                    {
                        hit.2 -= 1;
                    } else {
                        out.push(JdChange {
                            path: format!("{path}[+]"),
                            kind: JdKind::Add,
                            before: None,
                            after: Some(jd_preview(item)),
                        });
                    }
                }
                for (_, value, count) in pool {
                    for _ in 0..count {
                        out.push(JdChange {
                            path: format!("{path}[-]"),
                            kind: JdKind::Delete,
                            before: Some(jd_preview(&value)),
                            after: None,
                        });
                    }
                }
            } else {
                for index in 0..left.len().max(right.len()) {
                    let p = format!("{path}[{index}]");
                    match (left.get(index), right.get(index)) {
                        (Some(l), Some(r)) => jd_walk(l, r, &p, out, ignore_order),
                        (None, Some(r)) => out.push(JdChange {
                            path: p,
                            kind: JdKind::Add,
                            before: None,
                            after: Some(jd_preview(r)),
                        }),
                        (Some(l), None) => out.push(JdChange {
                            path: p,
                            kind: JdKind::Delete,
                            before: Some(jd_preview(l)),
                            after: None,
                        }),
                        (None, None) => {}
                    }
                }
            }
        }
        (serde_json::Value::Object(left), serde_json::Value::Object(right)) => {
            let keys = left
                .keys()
                .chain(right.keys())
                .collect::<std::collections::BTreeSet<_>>();
            for key in keys {
                let p = jd_path(path, key);
                match (left.get(key), right.get(key)) {
                    (Some(l), Some(r)) => jd_walk(l, r, &p, out, ignore_order),
                    (None, Some(r)) => out.push(JdChange {
                        path: p,
                        kind: JdKind::Add,
                        before: None,
                        after: Some(jd_preview(r)),
                    }),
                    (Some(l), None) => out.push(JdChange {
                        path: p,
                        kind: JdKind::Delete,
                        before: Some(jd_preview(l)),
                        after: None,
                    }),
                    (None, None) => {}
                }
            }
        }
        _ if a != b => out.push(JdChange {
            path: path.to_string(),
            kind: JdKind::Change,
            before: Some(jd_preview(a)),
            after: Some(jd_preview(b)),
        }),
        _ => {}
    }
}

fn jd_changes(
    left: &str,
    right: &str,
    ignore_order: bool,
) -> Result<Option<Vec<JdChange>>, String> {
    if left.trim().is_empty() || right.trim().is_empty() {
        return Ok(None);
    }
    let a = serde_json::from_str::<serde_json::Value>(left)
        .map_err(|error| format!("JSON: {error}"))?;
    let b = serde_json::from_str::<serde_json::Value>(right)
        .map_err(|error| format!("JSON: {error}"))?;
    let mut changes = Vec::new();
    jd_walk(&a, &b, "$", &mut changes, ignore_order);
    Ok(Some(changes))
}

fn jd_stats(changes: &[JdChange]) -> (usize, usize, usize) {
    let mut add = 0;
    let mut chg = 0;
    let mut del = 0;
    for change in changes {
        match change.kind {
            JdKind::Add => add += 1,
            JdKind::Change => chg += 1,
            JdKind::Delete => del += 1,
        }
    }
    (add, chg, del)
}

fn jd_report(changes: &[JdChange]) -> String {
    changes
        .iter()
        .map(|change| match change.kind {
            JdKind::Add => format!(
                "+ {} = {}",
                change.path,
                change.after.as_deref().unwrap_or("null")
            ),
            JdKind::Delete => format!(
                "- {} = {}",
                change.path,
                change.before.as_deref().unwrap_or("null")
            ),
            JdKind::Change => format!(
                "~ {}: {} → {}",
                change.path,
                change.before.as_deref().unwrap_or("null"),
                change.after.as_deref().unwrap_or("null")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn jd_sort_keys(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(jd_sort_keys).collect())
        }
        serde_json::Value::Object(object) => {
            let mut entries = object.into_iter().collect::<Vec<_>>();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, jd_sort_keys(value)))
                    .collect(),
            )
        }
        other => other,
    }
}

fn jd_transform_text(text: &str, mode: usize) -> String {
    if text.trim().is_empty() {
        return text.to_string();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return text.to_string();
    };
    let value = if mode == 2 {
        jd_sort_keys(value)
    } else {
        value
    };
    let formatted = if mode == 1 {
        serde_json::to_string(&value)
    } else {
        serde_json::to_string_pretty(&value)
    };
    formatted.unwrap_or_else(|_| text.to_string())
}

fn jd_tint(color: gpui::Hsla) -> gpui::Hsla {
    gpui::Hsla { a: 0.12, ..color }
}

fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    let cleaned = input
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect::<String>();
    // 必须按字节校验：否则非 ASCII 十六进制字符会让下面的切片落在多字节字符中间并 panic
    if !cleaned.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid hex digit".into());
    }
    if cleaned.len() % 2 != 0 {
        return Err("odd number of digits".into());
    }
    (0..cleaned.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&cleaned[index..index + 2], 16).map_err(|error| error.to_string())
        })
        .collect()
}

fn multipart_boundary() -> String {
    format!("----GlyphBoundary{}", uuid::Uuid::new_v4().simple())
}

fn multipart_body(boundary: &str, fields: &[(String, String)]) -> String {
    let mut out = String::new();
    for (key, value) in fields {
        out.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
        ));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

fn body_placeholder(raw_lang: usize, language: glyph_core::Language) -> String {
    if raw_lang == 0 {
        "{ \"key\": \"value\" }".to_string()
    } else {
        tr(language, "dev.httpBodyPh")
    }
}

fn raw_content_type(raw_lang: usize) -> &'static str {
    match raw_lang {
        0 => "application/json",
        1 => "text/plain",
        _ => "application/xml",
    }
}

/// 对应 `URLSearchParams.toString()`：空格编码为 `+`，仅保留 `A-Za-z0-9*-._`
fn form_urlencode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn request_body(
    mode: usize,
    raw_lang: usize,
    raw: &str,
    form: &[(String, String)],
    urlencoded: &[(String, String)],
    boundary: &str,
) -> (String, Option<String>) {
    match mode {
        0 => (String::new(), None),
        1 => (
            multipart_body(boundary, form),
            Some(format!("multipart/form-data; boundary={boundary}")),
        ),
        2 => (
            urlencoded
                .iter()
                .map(|(key, value)| format!("{}={}", form_urlencode(key), form_urlencode(value)))
                .collect::<Vec<_>>()
                .join("&"),
            Some("application/x-www-form-urlencoded".to_string()),
        ),
        _ => (
            raw.to_string(),
            Some(raw_content_type(raw_lang).to_string()),
        ),
    }
}

struct JwtParts {
    header: String,
    payload: String,
    exp_info: Option<String>,
}

fn jwt_parts(
    token: &str,
    now: i64,
    language: glyph_core::Language,
) -> Result<Option<JwtParts>, String> {
    let parts = token.trim().split('.').collect::<Vec<_>>();
    if parts.len() < 2 {
        return Ok(None);
    }
    let decode = |part: &str| -> Result<serde_json::Value, String> {
        let bytes = URL_SAFE_NO_PAD
            .decode(part)
            .map_err(|error| error.to_string())?;
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    };
    let header = decode(parts[0])?;
    let payload = decode(parts[1])?;
    let exp_info = payload
        .get("exp")
        .and_then(|value| value.as_f64())
        .and_then(|exp| {
            chrono::DateTime::<chrono::Utc>::from_timestamp(exp as i64, 0).map(|utc| {
                let state = if exp > now as f64 {
                    tr(language, "dev.jwtValid")
                } else {
                    tr(language, "dev.jwtExpired")
                };
                format!(
                    "{} · {state}",
                    utc.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                )
            })
        });
    Ok(Some(JwtParts {
        header: serde_json::to_string_pretty(&header).unwrap_or_default(),
        payload: serde_json::to_string_pretty(&payload).unwrap_or_default(),
        exp_info,
    }))
}

#[cfg(test)]
fn jwt_inspect(token: &str, now: i64, language: glyph_core::Language) -> Result<String, String> {
    let parts = jwt_parts(token, now, language)?
        .ok_or_else(|| "expected header.payload.signature".to_string())?;
    let mut output = format!("Header\n{}\n\nPayload\n{}", parts.header, parts.payload);
    // 原版把 exp 放在 Payload 标题旁：本地时间 + 未过期/已过期
    if let Some(exp_info) = parts.exp_info {
        output.push_str(&format!("\n\nexp: {exp_info}"));
    }
    Ok(output)
}

fn text_op(input: &str, action: usize) -> String {
    match action {
        0 => input.to_uppercase(),
        1 => input.to_lowercase(),
        2 => {
            // 对应原版 `s.replace(/\b\w/g, c => c.toUpperCase())`
            let mut out = String::new();
            let mut prev_word = false;
            for ch in input.chars() {
                let is_word = ch.is_ascii_alphanumeric() || ch == '_';
                if is_word && !prev_word {
                    out.extend(ch.to_uppercase());
                } else {
                    out.push(ch);
                }
                prev_word = is_word;
            }
            out
        }
        3 => input
            .split('\n')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n"),
        4 => input
            .split('\n')
            .filter(|line| !line.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        5 => {
            let mut seen: Vec<&str> = Vec::new();
            for line in input.split('\n') {
                if !seen.contains(&line) {
                    seen.push(line);
                }
            }
            seen.join("\n")
        }
        6 => {
            let mut items = input.split('\n').collect::<Vec<_>>();
            items.sort();
            items.join("\n")
        }
        7 => {
            let mut items = input.split('\n').collect::<Vec<_>>();
            items.sort();
            items.reverse();
            items.join("\n")
        }
        _ => input.split('\n').rev().collect::<Vec<_>>().join("\n"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffTag {
    Equal,
    Add,
    Delete,
}

struct TextDiffRow {
    an: Option<usize>,
    bn: Option<usize>,
    tag: DiffTag,
    text: String,
}

fn text_diff_rows(left: &str, right: &str) -> (Vec<TextDiffRow>, usize, usize) {
    if left.is_empty() && right.is_empty() {
        return (Vec::new(), 0, 0);
    }
    let old_lines = left.split('\n').collect::<Vec<_>>();
    let new_lines = right.split('\n').collect::<Vec<_>>();
    let mut rows = Vec::new();
    let mut added = 0;
    let mut removed = 0;
    for change in TextDiff::from_slices(&old_lines, &new_lines).iter_all_changes() {
        let tag = match change.tag() {
            similar::ChangeTag::Equal => DiffTag::Equal,
            similar::ChangeTag::Insert => {
                added += 1;
                DiffTag::Add
            }
            similar::ChangeTag::Delete => {
                removed += 1;
                DiffTag::Delete
            }
        };
        rows.push(TextDiffRow {
            an: change.old_index().map(|index| index + 1),
            bn: change.new_index().map(|index| index + 1),
            tag,
            text: change.value().to_string(),
        });
    }
    (rows, added, removed)
}

fn text_diff_report(rows: &[TextDiffRow]) -> String {
    rows.iter()
        .map(|row| {
            let sign = match row.tag {
                DiffTag::Equal => " ",
                DiffTag::Add => "+",
                DiffTag::Delete => "-",
            };
            format!("{sign} {}", row.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 原版 `pascal`：按非 ASCII 字母数字切段、逐段首字母大写，全空回落 `Value`
fn ts_pascal(input: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                out.extend(ch.to_uppercase());
            } else {
                out.push(ch);
            }
            upper = false;
        } else {
            upper = true;
        }
    }
    if out.is_empty() { "Value".into() } else { out }
}

/// 原版 `singular`：以 s 结尾去掉 s，否则加 `Item`
fn ts_singular(name: &str) -> String {
    if name.chars().last().is_some_and(|ch| ch == 's' || ch == 'S') {
        name.chars().take(name.chars().count() - 1).collect()
    } else {
        format!("{name}Item")
    }
}

/// 原版 `buildType`：对象拆成独立 interface 追加进 `out`，返回引用到的类型名
fn ts_build_type(
    value: &serde_json::Value,
    hint: &str,
    out: &mut Vec<String>,
    opt_null: bool,
    ro: bool,
) -> String {
    match value {
        serde_json::Value::Null => "null".into(),
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return "unknown[]".into();
            }
            let hint = ts_singular(hint);
            let mut parts: Vec<String> = Vec::new();
            for item in items {
                let name = ts_build_type(item, &hint, out, opt_null, ro);
                if !parts.contains(&name) {
                    parts.push(name);
                }
            }
            let one = parts.len() == 1;
            let inner = if one {
                parts.pop().unwrap_or_default()
            } else {
                format!("({})", parts.join(" | "))
            };
            format!("{inner}[]")
        }
        serde_json::Value::Object(object) => {
            let iface = ts_pascal(hint);
            let mut lines = Vec::new();
            for (key, value) in object {
                let name = ts_build_type(value, key, out, opt_null, ro);
                let safe = key
                    .starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
                    && key
                        .chars()
                        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
                let key = if safe {
                    key.clone()
                } else if key.is_empty() {
                    "\"\"".into()
                } else {
                    format!("\"{key}\"")
                };
                let opt = if opt_null && value.is_null() { "?" } else { "" };
                let ro_prefix = if ro { "readonly " } else { "" };
                lines.push(format!("  {ro_prefix}{key}{opt}: {name};"));
            }
            let body = if lines.is_empty() {
                "\n".to_string()
            } else {
                format!("\n{}\n", lines.join("\n"))
            };
            out.push(format!("export interface {iface} {{{body}}}"));
            iface
        }
        serde_json::Value::String(_) => "string".into(),
        serde_json::Value::Number(_) => "number".into(),
        serde_json::Value::Bool(_) => "boolean".into(),
    }
}

/// 原版 `tsResult`：解析失败报错，数组/标量根额外补一行 `export type`
fn ts_types(input: &str, root: &str, opt_null: bool, ro: bool) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let value: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|error| format!("JSON: {error}"))?;
    let mut out = Vec::new();
    let root_iface = ts_pascal(root);
    if value.is_object() {
        ts_build_type(&value, root, &mut out, opt_null, ro);
        return Ok(out.join("\n\n"));
    }
    let name = ts_build_type(&value, root, &mut out, opt_null, ro);
    let mut code = String::new();
    if !out.is_empty() {
        code.push_str(&out.join("\n\n"));
        code.push_str("\n\n");
    }
    code.push_str(&format!("export type {root_iface} = {name};"));
    Ok(code)
}

// ---------------- 纯逻辑：超长单行防护 ----------------

/// `gpui-widgets` 的 `TextArea::prepaint` 对每条逻辑行无条件整行 `shape_line`，没有视口裁剪，
/// 所以卡死只取决于最长那一行，与总量无关。实测（debug 构建，真机 Ctrl+V，`IsHungAppWindow` 采样）：
/// 单行 94KB/153KB 不冻；单行 250KB 冻 8s；380KB 冻 >34s 未恢复；1MB 冻 >112s 未恢复；
/// 而 2.2MB / 12.6 万行（最长行 44 字符）与 2MB / 每行 2000 字符都全程不冻。
/// 20_000 字符的行按该曲线远在最差安全档之内，超过就必须在进框之前折掉。
const MAX_EDITOR_LINE: usize = 20_000;

/// 是否存在需要防护的超长行。
fn has_long_line(text: &str, limit: usize) -> bool {
    text.split('\n').any(|line| line.len() > limit)
}

/// 只用于展示：把超过 `limit` 的行按字符边界硬折成真换行。复制 / 下载读的是
/// `json_full` / `extra_full` 这份未折的原文，所以语义无损。
fn wrap_for_display(text: &str, limit: usize) -> String {
    if !has_long_line(text, limit) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 1024);
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut rest = line;
        let mut first = true;
        while !rest.is_empty() {
            if !first {
                out.push('\n');
            }
            first = false;
            let mut cut = rest.len().min(limit);
            while cut > 0 && !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            let (head, tail) = rest.split_at(cut);
            out.push_str(head);
            rest = tail;
        }
    }
    out
}

/// 写入展示用的文本框并归到顶部：`set_text_silent` 会把光标落到文末，渲染时视图跟着光标滚到底，
/// 而原版 `JsonViewer` 换文档后停在第一行。
fn write_output(area: &Entity<TextArea>, text: String, cx: &mut Context<DevTool>) {
    let shown = wrap_for_display(&text, MAX_EDITOR_LINE);
    area.update(cx, |view, cx| {
        view.set_text_silent(shown, cx);
        view.set_scroll_offset(px(0.), cx);
    });
}

// ---------------- 纯逻辑：折叠（对齐原版 JsonViewer 的 foldAll） ----------------

/// 把折叠结果写进展示用的文本框；空结果直接跳过，避免把占位提示折成乱码。
fn apply_fold(area: &Entity<TextArea>, full: &str, folded: bool, cx: &mut Context<DevTool>) {
    if full.is_empty() {
        return;
    }
    let shown = if folded {
        fold_all(full)
    } else {
        full.to_string()
    };
    write_output(area, shown, cx);
    cx.notify();
}

/// 原版 `JsonViewer.foldAll()` 走的是 CodeMirror 的 `foldAll` 命令：每个 `{`/`[` 到配对
/// 闭合之间的整段区间被换成一个 `…` 占位，开括号行与闭括号行的首尾留在同一行上。
/// gpui-widgets 的 TextArea 没有折叠原语，这里按同样的语义做纯文本变换：
/// 折叠只影响展示，复制 / 下载读的是折叠前的完整文本（原版 `copy(jsonOut)` 同理）。
fn fold_all(text: &str) -> String {
    let lines = text.lines().collect::<Vec<_>>();
    let closes = fold_targets(&lines);
    let mut folded = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        match closes[index] {
            // 外层一折，里面的嵌套区间整段跳过，和 CodeMirror 的渲染结果一致
            Some(close) => {
                folded.push(format!(
                    "{} … {}",
                    lines[index].trim_end(),
                    lines[close].trim()
                ));
                index = close + 1;
            }
            None => {
                folded.push(lines[index].to_string());
                index += 1;
            }
        }
    }
    let mut out = folded.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// 找出每个「行尾是 `{` / `[`」的行配对的闭合行号；单行区间和括号不配对的文本一律不收。
fn fold_targets(lines: &[&str]) -> Vec<Option<usize>> {
    let mut closes = vec![None; lines.len()];
    let mut stack: Vec<(usize, char)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let mut in_string = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }
            match ch {
                '"' => in_string = true,
                '{' | '[' => stack.push((index, ch)),
                '}' | ']' => {
                    // 括号错位说明不是结构化文本，宁可不折也不要折出错觉
                    let matches = stack
                        .last()
                        .is_some_and(|(_, opener)| (*opener == '{') == (ch == '}'));
                    if !matches {
                        return vec![None; lines.len()];
                    }
                    let (open, opener) = stack.pop().unwrap_or((index, ch));
                    if open == index || closes[open].is_some() {
                        continue;
                    }
                    // 只有「开括号是行尾、闭括号是行首」时，折叠后的那一行才不丢内容
                    if lines[open].trim_end().ends_with(opener) && line.trim_start().starts_with(ch)
                    {
                        closes[open] = Some(index);
                    }
                }
                _ => {}
            }
        }
    }
    closes
}

// ---------------- 纯逻辑：人民币大写 / 进制 / 对比度 / 时间戳 ----------------

const RMB_DIGITS: [&str; 10] = ["零", "壹", "贰", "叁", "肆", "伍", "陆", "柒", "捌", "玖"];
const RMB_UNITS: [&str; 4] = ["", "拾", "佰", "仟"];
const RMB_SECTIONS: [&str; 5] = ["", "万", "亿", "万亿", "亿亿"];

fn rmb_integer(int_str: &str) -> String {
    let digits: Vec<usize> = int_str.chars().map(|ch| ch as usize - 48).collect();
    let len = digits.len();
    let mut result = String::new();
    let mut zero = false;
    for i in 0..len {
        let d = digits[i];
        let pos = len - 1 - i;
        let sec_idx = pos / 4;
        let in_sec = pos % 4;
        if d == 0 {
            zero = true;
        } else {
            if zero {
                result.push('零');
                zero = false;
            }
            result.push_str(RMB_DIGITS[d]);
            result.push_str(RMB_UNITS[in_sec]);
        }
        if in_sec == 0 && sec_idx > 0 {
            // 该确四位全为零时不写节权位，避免出现「零万」
            let has_non_zero = (i.saturating_sub(3)..=i).any(|k| digits[k] != 0);
            if has_non_zero {
                result.push_str(RMB_SECTIONS[sec_idx.min(RMB_SECTIONS.len() - 1)]);
                zero = false;
            }
        }
    }
    result
}

/// 金额转人民币大写；`Err(())` 表示输入不是合法数字金额。
/// 以「分」为单位做整数运算，避免浮点误差。
fn to_rmb_uppercase(input: &str) -> Result<String, ()> {
    let mut cleaned: String = input
        .trim()
        .chars()
        .filter(|ch| !matches!(ch, '¥' | '￥' | ',' | ' ' | '\t' | '\n' | '\r'))
        .collect();
    if cleaned.ends_with('元') {
        cleaned.pop();
    }
    if cleaned.is_empty() {
        return Ok(String::new());
    }
    let negative = cleaned.starts_with('-');
    if negative {
        cleaned.remove(0);
    }
    let mut parts = cleaned.splitn(2, '.');
    let int_str = parts.next().unwrap_or("");
    let frac_str = parts.next().unwrap_or("");
    if int_str.is_empty() && frac_str.is_empty() {
        return Err(());
    }
    if !int_str.chars().all(|ch| ch.is_ascii_digit())
        || !frac_str.chars().all(|ch| ch.is_ascii_digit())
        || int_str.len() > 20
    {
        return Err(());
    }
    let mut fraction = frac_str.to_string();
    while fraction.len() < 2 {
        fraction.push('0');
    }
    let mut cents: u128 = format!(
        "{}{}",
        if int_str.is_empty() { "0" } else { int_str },
        &fraction[..2]
    )
    .parse()
    .map_err(|_| ())?;
    if frac_str.chars().nth(2).is_some_and(|digit| digit >= '5') {
        cents += 1;
    }
    let yuan = cents / 100;
    let frac = (cents % 100) as usize;
    let jiao = frac / 10;
    let fen = frac % 10;
    let mut result = String::new();
    if yuan > 0 {
        result = rmb_integer(&yuan.to_string()) + "元";
    }
    if jiao == 0 && fen == 0 {
        if result.is_empty() {
            result = "零元".to_string();
        }
        result.push('整');
    } else {
        if jiao > 0 {
            result.push_str(RMB_DIGITS[jiao]);
            result.push('角');
        } else if !result.is_empty() {
            result.push('零');
        }
        if fen > 0 {
            result.push_str(RMB_DIGITS[fen]);
            result.push('分');
        } else {
            result.push('整');
        }
    }
    Ok(format!("{}{result}", if negative { "负" } else { "" }))
}

const RADIX_DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
const BIG_LIMB_BASE: u64 = 1_000_000_000;

fn big_mul_add(limbs: &mut Vec<u32>, mul: u32, add: u32) {
    let mut carry = u64::from(add);
    for limb in limbs.iter_mut() {
        let value = u64::from(*limb) * u64::from(mul) + carry;
        *limb = (value % BIG_LIMB_BASE) as u32;
        carry = value / BIG_LIMB_BASE;
    }
    while carry > 0 {
        limbs.push((carry % BIG_LIMB_BASE) as u32);
        carry /= BIG_LIMB_BASE;
    }
}

fn big_div_rem(limbs: &mut Vec<u32>, divisor: u32) -> u32 {
    let mut rem = 0u64;
    for limb in limbs.iter_mut().rev() {
        let current = rem * BIG_LIMB_BASE + u64::from(*limb);
        *limb = (current / u64::from(divisor)) as u32;
        rem = current % u64::from(divisor);
    }
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
    rem as u32
}

fn big_format(mut limbs: Vec<u32>, radix: u32) -> String {
    if limbs.is_empty() {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while !limbs.is_empty() {
        let rem = big_div_rem(&mut limbs, radix);
        digits.push(char::from_digit(rem, radix).unwrap_or('0'));
    }
    digits.into_iter().rev().collect()
}

/// 原版 `parseBase` 用 BigInt，这里用十进制 limb 实现任意长度整数转换
/// 返回 `(十进制, 十六进制, 八进制, 二进制)`
fn radix_convert(input: &str, base: u32) -> Option<(String, String, String, String)> {
    if !(2..=36).contains(&base) {
        return None;
    }
    let mut text = input.trim();
    let mut negative = false;
    if let Some(rest) = text.strip_prefix('-') {
        negative = true;
        text = rest;
    }
    if text.is_empty() {
        return None;
    }
    let mut limbs: Vec<u32> = Vec::new();
    for ch in text.chars() {
        if !ch.is_ascii() {
            return None;
        }
        let lower = ch.to_ascii_lowercase() as u8;
        let digit = RADIX_DIGITS
            .iter()
            .position(|candidate| *candidate == lower)?;
        if digit as u32 >= base {
            return None;
        }
        big_mul_add(&mut limbs, base, digit as u32);
    }
    let sign = if negative && !limbs.is_empty() {
        "-"
    } else {
        ""
    };
    let dec = big_format(limbs.clone(), 10);
    let hex = big_format(limbs.clone(), 16).to_uppercase();
    let oct = big_format(limbs.clone(), 8);
    let bin = big_format(limbs, 2);
    Some((
        format!("{sign}{dec}"),
        format!("{sign}{hex}"),
        format!("{sign}{oct}"),
        format!("{sign}{bin}"),
    ))
}

fn hex_to_rgb(hex: &str) -> Option<[u8; 3]> {
    let cleaned = hex.trim().trim_start_matches('#').to_ascii_lowercase();
    if cleaned.len() != 6 || !cleaned.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(&cleaned, 16).ok()?;
    Some([
        ((value >> 16) & 255) as u8,
        ((value >> 8) & 255) as u8,
        (value & 255) as u8,
    ])
}

/// WCAG 2.1 相对亮度
fn relative_luminance(rgb: [u8; 3]) -> f64 {
    let channels = rgb.map(|value| {
        let scaled = f64::from(value) / 255.0;
        if scaled <= 0.03928 {
            scaled / 12.92
        } else {
            ((scaled + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * channels[0] + 0.7152 * channels[1] + 0.0722 * channels[2]
}

/// `(对比度, AA, AA 大字号, AAA)`
fn contrast(foreground: &str, background: &str) -> Option<(f64, bool, bool, bool)> {
    let l1 = relative_luminance(hex_to_rgb(foreground)?);
    let l2 = relative_luminance(hex_to_rgb(background)?);
    let ratio = (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05);
    Some((ratio, ratio >= 4.5, ratio >= 3.0, ratio >= 7.0))
}

/// 时间戳与日期字符串互转，返回 `(unix 秒, 本地时间)`
fn timestamp_pair(input: &str) -> Option<(String, String, String)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(stamp) = trimmed.parse::<i64>() {
        // 和原版一样，10 位以内按秒、更长按毫秒解释，否则 13 位时间戳会跳到公元 4 万年
        let utc = if trimmed.len() <= 10 {
            chrono::DateTime::<chrono::Utc>::from_timestamp(stamp, 0)?
        } else {
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(stamp)?
        };
        return Some((
            utc.timestamp().to_string(),
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            utc.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ));
    }
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        let utc = parsed.with_timezone(&chrono::Utc);
        return Some((
            utc.timestamp().to_string(),
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            utc.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        ));
    }
    let naive = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .or_else(|_| {
            chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
                .map(|date| date.and_hms_opt(0, 0, 0).unwrap_or_default())
        })
        .ok()?;
    // 输入没有时区信息时按本地时区解释，和原版 `new Date(...)` 一致；
    // 否则「本地时间字符串 → 时间戳」再反向转回来会对不上
    use chrono::TimeZone as _;
    let local = chrono::Local.from_local_datetime(&naive).single()?;
    Some((
        local.timestamp().to_string(),
        local.format("%Y-%m-%d %H:%M:%S").to_string(),
        local
            .to_utc()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
    ))
}

fn format_time_report(input: &str, language: glyph_core::Language) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let invalid = || tr(language, "dev.invalid").to_string();
    if let Ok(number) = trimmed.parse::<f64>() {
        if !number.is_finite() {
            return invalid();
        }
        let millis = if trimmed.chars().count() <= 10 {
            number * 1000.0
        } else {
            number
        };
        let Some(utc) =
            chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis.trunc() as i64)
        else {
            return invalid();
        };
        return format!(
            "{}\nISO: {}",
            utc.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S"),
            utc.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        );
    }
    match timestamp_pair(trimmed) {
        Some((stamp, _, iso)) => {
            let millis = stamp
                .parse::<i64>()
                .ok()
                .and_then(|seconds| seconds.checked_mul(1000))
                .unwrap_or_default();
            format!("{millis} (ms)\n{iso}")
        }
        None => invalid(),
    }
}

/// 原版 `baseName`：去掉扩展名，空则回落 `image`
fn stem(name: &str) -> String {
    let trimmed = name.rsplit_once('.').map_or(name, |(head, _)| head);
    if trimmed.is_empty() {
        "image".into()
    } else {
        trimmed.into()
    }
}

/// 原版 `<input type="number">` 的 `v-model.number`：非法值回落到默认
fn number(text: &str, default: f64) -> f64 {
    text.trim().parse::<f64>().unwrap_or(default)
}

fn rgb_text(hex: &str) -> String {
    match hex_to_rgb(hex) {
        Some([r, g, b]) => format!("{r}, {g}, {b}"),
        None => "-".to_string(),
    }
}

/// 原版对整段文本求匹配并带上偏移；这里保留行号便于定位
fn regex_report(pattern: &str, text: &str, flags: &str) -> Result<Vec<String>, String> {
    if pattern.is_empty() {
        return Ok(Vec::new());
    }
    let parsed = parse_regex_flags(flags)?;
    let regex = regex::RegexBuilder::new(pattern)
        .case_insensitive(parsed.ignore_case)
        .multi_line(parsed.multi_line)
        .dot_matches_new_line(parsed.dot_all)
        .build()
        .map_err(|error| error.to_string())?;
    let format_match =
        |found: regex::Match<'_>| format!("{}..{}  {}", found.start(), found.end(), found.as_str());
    if parsed.sticky {
        let mut matches = Vec::new();
        let mut pos = 0;
        while pos <= text.len() {
            let Some(found) = regex.find_at(text, pos) else {
                break;
            };
            if found.start() != pos {
                break;
            }
            matches.push(format_match(found));
            if found.end() > found.start() {
                pos = found.end();
            } else if found.start() == text.len() {
                break;
            } else {
                pos = text[found.start()..]
                    .char_indices()
                    .nth(1)
                    .map(|(offset, _)| found.start() + offset)
                    .unwrap_or(text.len());
            }
        }
        return Ok(matches);
    }
    Ok(regex.find_iter(text).map(format_match).collect())
}

struct RegexFlags {
    ignore_case: bool,
    multi_line: bool,
    dot_all: bool,
    sticky: bool,
}

fn parse_regex_flags(flags: &str) -> Result<RegexFlags, String> {
    let mut parsed = RegexFlags {
        ignore_case: false,
        multi_line: false,
        dot_all: false,
        sticky: false,
    };
    let mut seen = String::new();
    for flag in flags.chars() {
        if seen.contains(flag) {
            return Err(format!("duplicate flag: {flag}"));
        }
        match flag {
            'd' | 'g' | 'u' | 'v' => {}
            'i' => parsed.ignore_case = true,
            'm' => parsed.multi_line = true,
            's' => parsed.dot_all = true,
            'y' => parsed.sticky = true,
            _ => return Err(format!("invalid flag: {flag}")),
        }
        seen.push(flag);
    }
    if seen.contains('u') && seen.contains('v') {
        return Err("flags u and v are mutually exclusive".to_string());
    }
    Ok(parsed)
}

fn labeled_row(
    label: impl Into<gpui::SharedString>,
    value: impl Into<gpui::SharedString>,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .text_sm()
                .text_color(theme::text_secondary())
                .child(label.into()),
        )
        .child(div().text_sm().child(value.into()))
}

fn invalid_notice(text: String) -> impl IntoElement {
    // `.dev-err`：浅底 + 红色描边，等宽 13px
    err_strip(text, 13.)
}

/// 原版 HttpTool 的 `.err`：和 `.dev-err` 同形，只有字号是 12.5px
fn http_err(text: String) -> impl IntoElement {
    err_strip(text, 12.5)
}

fn err_strip(text: String, size: f32) -> gpui::Div {
    div()
        .flex_shrink_0()
        .rounded(px(6.))
        .border_1()
        .border_color(style::error())
        .bg(style::surface())
        .px(px(12.))
        .py(px(8.))
        .font_family(style::MONO)
        .text_size(px(size))
        .text_color(style::error())
        .child(format!("⚠ {text}"))
}

fn hint_notice(text: String) -> impl IntoElement {
    // 空态沿用 `.dev-io` 的描边白底，只是文字变灰
    io_box().text_color(theme::text_placeholder()).child(text)
}

/// `.dev-io`：输出区——白底、1px 描边、8px 圆角、等宽 13px / 行高 1.5
fn io_box() -> gpui::Div {
    div()
        .flex_shrink_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::border())
        .bg(style::bg())
        .px(px(14.))
        .py(px(12.))
        .font_family(style::MONO)
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(theme::text())
}

/// `.resp-head .meta`：响应体积 / 耗时 / 空态提示
fn http_meta(text: String) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(theme::text_secondary())
        .child(text)
}

/// 原版 `.side-empty`：灰字居中空态
fn side_empty(text: String) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px(px(10.))
        .py(px(16.))
        .text_center()
        .text_size(px(12.5))
        .text_color(theme::text_secondary())
        .child(text)
}

/// 原版 `METHOD_COLOR`：侧栏方法列的取色表
fn method_hex(method: usize) -> &'static str {
    [
        "#1a7f37", "#d97706", "#0969da", "#8250df", "#cf222e", "#6e7781", "#6e7781",
    ]
    .get(method)
    .copied()
    .unwrap_or("#6e7781")
}

/// 原版 `.item .m`：侧栏固定 46px 的等宽方法列
fn method_tag(method: usize) -> impl IntoElement {
    div()
        .w(px(46.))
        .flex_shrink_0()
        .font_family(style::MONO)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(rgb_color(method_hex(method)))
        .child(METHODS.get(method).copied().unwrap_or("GET"))
}

/// 原版 `.resp-tabs .badge`：标签后的小圆角计数
fn http_badge(count: usize) -> impl IntoElement {
    div()
        .ml(px(6.))
        .px(px(6.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::border())
        .bg(crate::style::bg())
        .text_size(px(11.))
        .text_color(theme::text_secondary())
        .child(count.to_string())
}

fn rgb_color(hex: &str) -> gpui::Rgba {
    let [r, g, b] = hex_to_rgb(hex).unwrap_or([128, 128, 128]);
    let channel = |value: u8| f32::from(value) / 255.0;
    gpui::Rgba {
        r: channel(r),
        g: channel(g),
        b: channel(b),
        a: 1.0,
    }
}

fn color_swatch(
    index: usize,
    hex: &str,
    active: bool,
    cx: &mut Context<DevTool>,
) -> impl IntoElement {
    div()
        .id(("color-swatch", index))
        .size(px(34.))
        .h(px(32.))
        .flex_shrink_0()
        .rounded(px(6.))
        .border_1()
        .border_color(if active {
            theme::primary()
        } else {
            theme::border()
        })
        .bg(rgb_color(hex))
        .cursor(CursorStyle::PointingHand)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.color_picker = if this.color_picker == Some(index) {
                None
            } else {
                Some(index)
            };
            cx.notify();
        }))
}

fn color_cell(
    index: usize,
    target: usize,
    color: &'static str,
    cx: &mut Context<DevTool>,
) -> impl IntoElement {
    div()
        .id(("color-cell", index))
        .w(px(28.))
        .h(px(24.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::border())
        .bg(rgb_color(color))
        .cursor(CursorStyle::PointingHand)
        .on_click(cx.listener(move |this, _, _, cx| {
            let field = if target == 0 {
                &this.fg_hex
            } else {
                &this.bg_hex
            };
            field.update(cx, |input, cx| {
                input.set_text_silent(color.to_string(), cx);
            });
            this.color_picker = None;
            cx.notify();
        }))
}

const COLOR_PALETTE: [&str; 24] = [
    "#000000", "#ffffff", "#0969da", "#1a7f37", "#9a6700", "#cf222e", "#6e7781", "#d0d7de",
    "#54aeff", "#4ac26b", "#d4a72c", "#ff8182", "#24292f", "#f6f8fa", "#218bff", "#2da44e",
    "#bf8700", "#a40e26", "#57606a", "#afb8c1", "#8250df", "#bf4b8b", "#1b7c83", "#fb8c00",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_line_guard_looks_at_lines_not_total_size() {
        assert!(!has_long_line(&"a".repeat(20_000), MAX_EDITOR_LINE));
        assert!(has_long_line(&"a".repeat(20_001), MAX_EDITOR_LINE));
        // 1.4MB 摊成十万行是安全的：卡死只取决于最长那一行，与总量无关
        let many_lines = vec!["short line here"; 100_000].join("\n");
        assert!(many_lines.len() > 1_000_000);
        assert!(!has_long_line(&many_lines, MAX_EDITOR_LINE));
    }

    #[test]
    fn wrap_for_display_splits_long_lines_without_breaking_characters() {
        assert_eq!(wrap_for_display("ab\ncd", 10), "ab\ncd");
        let source = "中文abc".repeat(6);
        let wrapped = wrap_for_display(&source, 7);
        assert!(wrapped.lines().count() > 1);
        assert!(wrapped.lines().all(|line| line.len() <= 7));
        assert_eq!(wrapped.replace('\n', ""), source);
        // 折过的文本再折一次不会继续变碎
        assert_eq!(wrap_for_display(&wrapped, 7), wrapped);
    }

    #[test]
    fn fold_wraps_every_bracket_block_in_one_line() {
        let source = "{\n  \"a\": 1,\n  \"b\": {\n    \"c\": [\n      1,\n      2\n    ]\n  }\n}";
        // 外层一折，内层整段被吞掉，等价于 CodeMirror foldAll 的最终渲染
        assert_eq!(fold_all(source), "{ … }");
        assert_eq!(fold_all("[\n  1,\n  2\n]"), "[ … ]");
    }

    #[test]
    fn fold_falls_back_to_the_outermost_line_when_the_root_is_not_foldable() {
        // 首行 `{` 后面还有内容 ⇒ 根区间折不干净，此时每个子区间各折一行
        let source = "{ \"user\": {\n    \"id\": 1\n  },\n  \"ok\": true\n}";
        assert_eq!(fold_all(source), "{ \"user\": { … },\n  \"ok\": true\n}");
    }

    #[test]
    fn fold_keeps_prefix_and_suffix_of_the_matching_lines() {
        let array = "items: [\n  1,\n  2\n],";
        assert_eq!(fold_all(array), "items: [ … ],");
        let ts = "export interface Root {\n  id: number;\n  tags: {\n    a: string;\n  };\n}";
        assert_eq!(fold_all(ts), "export interface Root { … }");
    }

    #[test]
    fn fold_leaves_flat_or_unstructured_text_alone() {
        assert_eq!(fold_all("{\"a\":1}"), "{\"a\":1}");
        assert_eq!(fold_all("No differences"), "No differences");
        assert_eq!(fold_all(""), "");
        assert_eq!(fold_all("a\nb"), "a\nb");
        assert_eq!(fold_all("a\n"), "a\n");
        // 括号未闭合 / 不配对：宁可不折，也不要把用户的文本折乱
        assert_eq!(fold_all("{\n  \"a\": 1"), "{\n  \"a\": 1");
        assert_eq!(fold_all("]\n{\n  1\n}"), "]\n{\n  1\n}");
    }

    #[test]
    fn fold_ignores_brackets_inside_strings() {
        let source = "{\n  \"s\": \"}}{[\",\n  \"n\": 1\n}";
        assert_eq!(fold_all(source), "{ … }");
        // 字符串里的转义引号不能提前结束字面量
        let escaped = "{\n  \"s\": \"\\\"}\"\n}";
        assert_eq!(fold_all(escaped), "{ … }");
    }

    #[test]
    fn json_diff_reports_structural_changes_by_path() {
        let left = r#"{"user":{"id":1,"name":"a","tags":["x","y"]},"gone":true}"#;
        let right = r#"{"user":{"id":2,"name":"a","tags":["x","y","z"]},"added":1}"#;
        let changes = jd_changes(left, right, false).unwrap().unwrap();
        assert_eq!(jd_stats(&changes), (2, 1, 1));
        let report = jd_report(&changes);
        assert!(report.contains("~ $.user.id: 1 → 2"), "{report}");
        assert!(report.contains("+ $.user.tags[2] = \"z\""), "{report}");
        assert!(report.contains("+ $.added = 1"), "{report}");
        assert!(report.contains("- $.gone = true"), "{report}");
        // 键名不是合法标识符时用方括号引用
        let changes = jd_changes(r#"{"a-b":{"x":1}}"#, r#"{"a-b":{"x":1}}"#, false)
            .unwrap()
            .unwrap();
        assert!(changes.is_empty());
        let changes = jd_changes(r#"{"a-b":1}"#, r#"{"a-b":2}"#, false)
            .unwrap()
            .unwrap();
        assert_eq!(changes[0].path, "$[\"a-b\"]");
    }

    #[test]
    fn json_diff_ignores_array_order_with_duplicate_counts() {
        let left = r#"{"ids":[1,2,2,3]}"#;
        let right = r#"{"ids":[3,2,1]}"#;
        let changes = jd_changes(left, right, false).unwrap().unwrap();
        assert!(!changes.is_empty());
        let changes = jd_changes(left, right, true).unwrap().unwrap();
        assert_eq!(jd_stats(&changes), (0, 0, 1));
        assert_eq!(changes[0].path, "$.ids[-]");
        let changes = jd_changes(
            r#"[{"a":1,"b":2},{"c":3}]"#,
            r#"[{"c":3},{"b":2,"a":1}]"#,
            true,
        )
        .unwrap()
        .unwrap();
        assert!(changes.is_empty());
        let changes = jd_changes(r#"{"n":null}"#, r#"{"n":0}"#, false)
            .unwrap()
            .unwrap();
        assert_eq!(changes[0].kind, JdKind::Change);
        // 空输入不进入 ready；非法 JSON 给出错误
        assert!(jd_changes("", "{}", false).unwrap().is_none());
        assert!(jd_changes("{", "{}", false).is_err());
    }

    #[test]
    fn json_diff_transform_formats_minifies_and_sorts_keys() {
        let input = r#"{"b":1,"a":{"d":4,"c":3}}"#;
        assert_eq!(
            jd_transform_text(input, 0),
            "{\n  \"b\": 1,\n  \"a\": {\n    \"d\": 4,\n    \"c\": 3\n  }\n}"
        );
        assert_eq!(jd_transform_text(input, 1), input);
        assert_eq!(
            jd_transform_text(input, 2),
            "{\n  \"a\": {\n    \"c\": 3,\n    \"d\": 4\n  },\n  \"b\": 1\n}"
        );
        assert_eq!(
            jd_transform_text(r#"{"b":1,"a":2}"#, 2),
            "{\n  \"a\": 2,\n  \"b\": 1\n}"
        );
        // 解析失败保留原文，空白保持空白
        assert_eq!(jd_transform_text("{", 0), "{");
        assert_eq!(jd_transform_text("  ", 0), "  ");
        // 数组保持原顺序，只递归排序对象键
        assert_eq!(
            jd_transform_text(r#"[{"b":1,"a":2}]"#, 2),
            "[\n  {\n    \"a\": 2,\n    \"b\": 1\n  }\n]"
        );
    }

    #[test]
    fn rmb_matches_original_samples() {
        assert_eq!(to_rmb_uppercase("0").unwrap(), "零元整");
        assert_eq!(to_rmb_uppercase("1").unwrap(), "壹元整");
        assert_eq!(to_rmb_uppercase("123.45").unwrap(), "壹佰贰拾叁元肆角伍分");
        assert_eq!(to_rmb_uppercase("1000.00").unwrap(), "壹仟元整");
        assert_eq!(to_rmb_uppercase("1005.10").unwrap(), "壹仟零伍元壹角整");
        assert_eq!(
            to_rmb_uppercase("¥1,234,567.891").unwrap(),
            "壹佰贰拾叁万肆仟伍佰陆拾柒元捌角玖分"
        );
        assert_eq!(to_rmb_uppercase("-3.06").unwrap(), "负叁元零陆分");
        assert_eq!(to_rmb_uppercase("0.5").unwrap(), "伍角整");
        assert_eq!(to_rmb_uppercase("").unwrap(), "");
    }

    #[test]
    fn rmb_rejects_non_numbers_and_handles_sections() {
        assert!(to_rmb_uppercase("abc").is_err());
        assert!(to_rmb_uppercase("1.2.3").is_err());
        assert!(to_rmb_uppercase("12元3").is_err());
        assert_eq!(to_rmb_uppercase("100000000").unwrap(), "壹亿元整");
        assert_eq!(to_rmb_uppercase("100000001").unwrap(), "壹亿零壹元整");
        assert_eq!(to_rmb_uppercase("20004").unwrap(), "贰万零肆元整");
    }

    #[test]
    fn radix_converts_across_bases() {
        let expected = (
            "255".to_string(),
            "FF".to_string(),
            "377".to_string(),
            "11111111".to_string(),
        );
        assert_eq!(radix_convert("255", 10).unwrap(), expected);
        assert_eq!(radix_convert("ff", 16).unwrap(), expected);
        assert_eq!(radix_convert("377", 8).unwrap(), expected);
        assert_eq!(radix_convert("11111111", 2).unwrap(), expected);
        assert_eq!(radix_convert("-10", 10).unwrap().1, "-A");
    }

    #[test]
    fn radix_rejects_out_of_range_digits() {
        assert!(radix_convert("12", 2).is_none());
        assert!(radix_convert("g", 16).is_none());
        assert!(radix_convert("", 10).is_none());
        assert!(radix_convert("１２", 10).is_none());
        // 原版用 BigInt，不限制在 i128 以内
        let big = format!("1{}", "0".repeat(32));
        let (dec, hex, oct, bin) = radix_convert(&big, 16).unwrap();
        assert_eq!(dec, "340282366920938463463374607431768211456");
        assert_eq!(hex, big);
        assert_eq!(oct, format!("4{}", "0".repeat(42)));
        assert_eq!(bin, format!("1{}", "0".repeat(128)));
        assert_eq!(
            radix_convert("-ffffffffffffffff", 16).unwrap().0,
            "-18446744073709551615"
        );
        assert_eq!(radix_convert("-0", 10).unwrap().0, "0");
    }

    #[test]
    fn text_ops_match_legacy_behavior() {
        // 原版 `\b\w`：下划线属于单词字符，因此 `foo_bar` 只有 `f` 大写
        assert_eq!(text_op("hello-world foo_bar", 2), "Hello-World Foo_bar");
        assert_eq!(text_op(" a \n b ", 3), "a\nb");
        assert_eq!(text_op(" a \n\n b ", 4), " a \n b ");
        // 原版 dedup/sort/reverse 按 '\n' 切分，保留空行与行内空格
        assert_eq!(text_op("a\n\n a\na", 5), "a\n\n a");
        assert_eq!(text_op("b\na\n", 6), "\na\nb");
        assert_eq!(text_op("b\na\n", 7), "b\na\n");
        assert_eq!(text_op("a\nb\n", 8), "\nb\na");
        assert_eq!(text_op("Ab", 0), "AB");
        assert_eq!(text_op("Ab", 1), "ab");
    }

    #[test]
    fn text_diff_rows_report_line_numbers_and_stats() {
        let (rows, added, removed) = text_diff_rows("a\nb\nc", "a\nx\nc\nd");
        assert_eq!((added, removed), (2, 1));
        let pairs = rows
            .iter()
            .map(|row| (row.tag, row.an, row.bn, row.text.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            pairs,
            vec![
                (DiffTag::Equal, Some(1), Some(1), "a"),
                (DiffTag::Delete, Some(2), None, "b"),
                (DiffTag::Add, None, Some(2), "x"),
                (DiffTag::Equal, Some(3), Some(3), "c"),
                (DiffTag::Add, None, Some(4), "d"),
            ]
        );
        let report = text_diff_report(&rows);
        assert!(report.contains("- b"));
        assert!(report.contains("+ x"));
        assert!(text_diff_rows("", "").0.is_empty());
        let (rows, added, removed) = text_diff_rows("", "one");
        assert_eq!((rows.len(), added, removed), (2, 1, 1));
        assert_eq!(rows[0].tag, DiffTag::Delete);
        assert_eq!(rows[0].an, Some(1));
        assert_eq!(rows[1].tag, DiffTag::Add);
        assert_eq!(rows[1].bn, Some(1));
    }

    #[test]
    fn jwt_reports_expiration_state() {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"exp":1700000000,"sub":"u"}"#);
        let token = format!("{header}.{payload}.sig");
        let valid = jwt_inspect(&token, 1_699_999_999, glyph_core::Language::Zh).unwrap();
        assert!(valid.contains("\"sub\": \"u\""));
        assert!(valid.contains("未过期"));
        assert!(valid.contains("exp: "));
        let expired = jwt_inspect(&token, 1_700_000_001, glyph_core::Language::En).unwrap();
        assert!(expired.contains("Expired"));
        assert!(jwt_inspect("only-two", 0, glyph_core::Language::Zh).is_err());
        let no_exp = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode("{}"),
            URL_SAFE_NO_PAD.encode("{}")
        );
        assert!(
            !jwt_inspect(&no_exp, 0, glyph_core::Language::Zh)
                .unwrap()
                .contains("exp: ")
        );
    }

    #[test]
    fn http_body_modes_match_legacy() {
        let form = vec![
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "x y".to_string()),
        ];
        let (body, content_type) = request_body(1, 0, "", &form, &[], "B");
        assert_eq!(
            content_type.as_deref(),
            Some("multipart/form-data; boundary=B")
        );
        assert_eq!(
            body,
            "--B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--B\r\nContent-Disposition: form-data; name=\"b\"\r\n\r\nx y\r\n--B--\r\n"
        );
        let (body, content_type) = request_body(
            2,
            0,
            "",
            &[],
            &[("p".to_string(), "a b&c".to_string())],
            "B",
        );
        assert_eq!(body, "p=a+b%26c");
        assert_eq!(
            content_type.as_deref(),
            Some("application/x-www-form-urlencoded")
        );
        for (lang, expected) in [
            (0, "application/json"),
            (1, "text/plain"),
            (2, "application/xml"),
        ] {
            let (body, content_type) = request_body(3, lang, "{\"a\":1}", &[], &[], "B");
            assert_eq!(body, "{\"a\":1}");
            assert_eq!(content_type.as_deref(), Some(expected));
        }
        assert_eq!(
            request_body(0, 0, "ignored", &form, &[], "B"),
            (String::new(), None)
        );
    }

    #[test]
    fn old_http_requests_migrate_to_new_body_modes() {
        let mut raw = SavedRequest {
            id: String::new(),
            name: String::new(),
            method: 1,
            url: "https://example.com".to_string(),
            params: vec![("q".to_string(), "1".to_string())],
            params_on: Vec::new(),
            headers: vec![("User-Agent".to_string(), "Glyph/0.2".to_string())],
            headers_on: Vec::new(),
            body_mode: 1,
            raw_lang: 0,
            body: "{\"a\":1}".to_string(),
            form_data: Vec::new(),
            form_on: Vec::new(),
            urlencoded: Vec::new(),
            url_on: Vec::new(),
            timeout: 30,
            schema: 0,
        };
        normalize_request(&mut raw);
        assert!(!raw.id.is_empty());
        assert_eq!(raw.body_mode, 3);
        assert_eq!(raw.raw_lang, 0);
        assert_eq!(raw.body, "{\"a\":1}");
        assert_eq!(raw.params_on, vec![true]);
        assert_eq!(raw.headers_on, vec![true]);
        assert_eq!(raw.schema, STORE_SCHEMA);

        let mut form = raw.clone();
        form.schema = 0;
        form.body_mode = 3;
        form.body = "a=1&b=hello%20world".to_string();
        normalize_request(&mut form);
        assert_eq!(form.body_mode, 2);
        assert_eq!(
            form.urlencoded,
            vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "hello world".to_string()),
            ]
        );
        assert_eq!(form.url_on, vec![true, true]);
        assert!(form.body.is_empty());

        let mut text = raw.clone();
        text.schema = 0;
        text.body_mode = 2;
        normalize_request(&mut text);
        assert_eq!(text.body_mode, 3);
        assert_eq!(text.raw_lang, 1);

        let mut current = raw.clone();
        current.id.clear();
        normalize_request(&mut current);
        assert!(!current.id.is_empty());
        let kept = current.id.clone();
        normalize_request(&mut current);
        assert_eq!(current.id, kept);
    }

    #[test]
    fn contrast_matches_known_pairs() {
        let (ratio, aa, aa_large, aaa) = contrast("#000000", "#ffffff").unwrap();
        assert!((ratio - 21.0).abs() < 0.01);
        assert!(aa && aa_large && aaa);
        let (ratio, aa, _, _) = contrast("#777777", "#ffffff").unwrap();
        assert!((ratio - 4.48).abs() < 0.02);
        assert!(!aa);
        assert!(contrast("nope", "#fff").is_none());
    }

    #[test]
    fn timestamp_works_both_directions() {
        let (stamp, date, iso) = timestamp_pair("1700000000").unwrap();
        assert_eq!(stamp, "1700000000");
        assert_eq!(timestamp_pair(&date).unwrap().0, stamp);
        assert_eq!(iso, "2023-11-14T22:13:20.000Z");
        assert_eq!(
            timestamp_pair("2024-01-01 00:00:00").unwrap().0,
            timestamp_pair("2024-01-01T00:00:00").unwrap().0
        );
        // 13 位毫秒时间戳和原版一样按毫秒解释
        assert_eq!(timestamp_pair("1700000000000").unwrap().0, stamp);
        assert!(timestamp_pair("not a date").is_none());
        let report = format_time_report("1700000000", glyph_core::Language::Zh);
        assert!(report.ends_with("\nISO: 2023-11-14T22:13:20.000Z"));
        let millis = format_time_report("1700000000000", glyph_core::Language::Zh);
        assert_eq!(millis, report);
        let parsed = format_time_report("2024-01-01 00:00:00", glyph_core::Language::Zh);
        assert!(parsed.ends_with(" (ms)\n2023-12-31T16:00:00.000Z") || parsed.contains(" (ms)\n"));
        assert_eq!(
            format_time_report("not a date", glyph_core::Language::Zh),
            tr(glyph_core::Language::Zh, "dev.invalid")
        );
        assert_eq!(format_time_report("  ", glyph_core::Language::Zh), "");
    }

    #[test]
    fn regex_flags_match_javascript_subset() {
        assert_eq!(regex_report("a", "A a", "gi").unwrap().len(), 2);
        assert_eq!(regex_report("a", "A a", "").unwrap().len(), 1);
        assert_eq!(regex_report("a", "A a", "g").unwrap().len(), 1);
        assert_eq!(regex_report("\\d+", "12ab34", "gy").unwrap().len(), 1);
        assert_eq!(regex_report("\\d+", "12ab34", "g").unwrap().len(), 2);
        assert!(regex_report("a", "aaa", "z").is_err());
        assert!(regex_report("a", "aaa", "ii").is_err());
        assert!(regex_report("a", "aaa", "uv").is_err());
        assert!(regex_report("(", "x", "g").is_err());
        assert!(regex_report("", "x", "z").unwrap().is_empty());
        let multiline = regex_report("^b", "a\nb", "gm").unwrap();
        assert_eq!(multiline.len(), 1);
        assert!(regex_report("^b", "a\nb", "g").unwrap().is_empty());
        let dotall = regex_report("a.b", "a\nb", "gs").unwrap();
        assert_eq!(dotall.len(), 1);
        assert!(regex_report("a.b", "a\nb", "g").unwrap().is_empty());
    }

    #[test]
    fn http_helpers_match_original() {
        // 原版 shortUrl() = hostname + pathname，去掉 scheme、query、结尾斜杠
        assert_eq!(
            short_url("https://api.example.com/v1/users?q=1"),
            "api.example.com/v1/users"
        );
        assert_eq!(
            short_url("http://localhost:8080/health/"),
            "localhost:8080/health"
        );
        assert_eq!(short_url("https://a.com/#anchor"), "a.com");
        assert_eq!(short_url("api.example.com"), "api.example.com");
        assert_eq!(short_url(""), "");
        // 长 URL 不再截到 40 字符，交给 `.item .label` 的省略号
        assert_eq!(short_url(&"x".repeat(60)).chars().count(), 60);
        assert_eq!(ts_pascal("user_profile"), "UserProfile");
        assert_eq!(ts_pascal("  order-item 2"), "OrderItem2");
        assert_eq!(ts_pascal(""), "Value");
        assert_eq!(ts_singular("tags"), "tag");
        assert_eq!(ts_singular("items"), "item");
        assert_eq!(ts_singular("data"), "dataItem");
        assert_eq!(ts_singular("Categories"), "Categorie");
        // 原版 buildType：对象拆成独立 interface，嵌套数组用 singular 推名
        let json = r#"{"id":1,"tags":["a"],"user":{"name":"x","nick":null},"list":[{"k":2}]}"#;
        assert_eq!(
            ts_types(json, "Root", true, false).unwrap(),
            "export interface User {\n  name: string;\n  nick?: null;\n}\n\nexport interface ListItem {\n  k: number;\n}\n\nexport interface Root {\n  id: number;\n  tags: string[];\n  user: User;\n  list: ListItem[];\n}"
        );
        // 关掉 optNull 后 null 变必填；readonly 给每个字段加前缀
        assert!(
            ts_types(r#"{"a":null}"#, "R", false, false)
                .unwrap()
                .contains("a: null;")
        );
        assert!(
            ts_types(r#"{"a":1}"#, "R", true, true)
                .unwrap()
                .contains("readonly a: number;")
        );
        // 混合类型数组合成联合，空数组是 unknown[]
        assert!(
            ts_types(r#"{"x":[1,"a"]}"#, "R", true, false)
                .unwrap()
                .contains("x: (number | string)[];")
        );
        assert!(
            ts_types(r#"{"x":[]}"#, "R", true, false)
                .unwrap()
                .contains("x: unknown[];")
        );
        // 非对象根补 export type，数组元素是对象时照样拆接口
        assert_eq!(
            ts_types(r#"[{"a":1}]"#, "Root", true, false).unwrap(),
            "export interface RootItem {\n  a: number;\n}\n\nexport type Root = RootItem[];"
        );
        assert_eq!(
            ts_types("42", "", true, false).unwrap(),
            "export type Value = number;"
        );
        // 非法键名加引号，空输入不报错
        assert!(
            ts_types(r#"{"a-b":1}"#, "R", true, false)
                .unwrap()
                .contains("\"a-b\": number;")
        );
        assert_eq!(ts_types("  ", "R", true, false).unwrap(), "");
        assert!(ts_types("{", "R", true, false).is_err());
        // 原版 METHOD_COLOR 表，按 METHODS 顺序逐一对应
        let expected = [
            "#1a7f37", "#d97706", "#0969da", "#8250df", "#cf222e", "#6e7781", "#6e7781",
        ];
        for (index, hex) in expected.into_iter().enumerate() {
            assert_eq!(method_hex(index), hex, "{hex}");
        }
        // 越界方法回退到灰色，不能 panic
        assert_eq!(method_hex(7), "#6e7781");
        assert_eq!(method_hex(99), "#6e7781");
    }
}
