use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, CursorStyle, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, MouseButton, ParentElement, PathPromptOptions, Render,
    ScrollHandle, Styled, Window, div, prelude::*, px,
};
use gpui_widgets::{
    Button, ImageView, Markdown, Modal, TextArea, ToastItem, ToastStack,
    input::text_input::InputVariant, theme,
};

use crate::{common, style};
use glyph_core::i18n::tr;
use glyph_core::{EditorMode, FontSize, Language, LineWidth, Settings};
use glyph_services::{error::GlyphError, markdown};

enum PendingAction {
    New,
    Open(PathBuf),
    Close(PathBuf),
    Reload(PathBuf),
}

/// 原版 `EXPORT_CSS`（MarkdownTool.vue）：GitHub 风格正文排版，导出 HTML 与打印共用
const EXPORT_CSS: &str = "body{font-family:-apple-system,\"Segoe UI\",\"Microsoft YaHei\",sans-serif;line-height:1.7;color:#1f2328;max-width:860px;margin:40px auto;padding:0 24px}h1,h2,h3{line-height:1.3;margin:1.5em 0 .5em}h1{font-size:1.9em;border-bottom:1px solid #d0d7de;padding-bottom:.3em}h2{font-size:1.5em}h3{font-size:1.2em}p{margin:.8em 0}code{background:#f6f8fa;padding:2px 6px;border-radius:3px;font-family:Consolas,monospace;font-size:.9em}pre{background:#f6f8fa;padding:16px;border-radius:6px;overflow:auto;border:1px solid #d0d7de}pre code{background:transparent;padding:0}a{color:#0969da}blockquote{margin:1em 0;padding:.5em 1em;border-left:3px solid #0969da;background:#f6f8fa;color:#57606a}table{border-collapse:collapse;width:100%;margin:1em 0}th,td{border:1px solid #d0d7de;padding:8px 12px}th{background:#f6f8fa}img{max-width:100%}hr{border:0;border-top:1px solid #d0d7de;margin:2em 0}";

fn printable_html(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"zh\"><head><meta charset=\"utf-8\"><title>{title}</title><style>{EXPORT_CSS}</style></head><body><div class=\"markdown-body\">{body}</div></body></html>"
    )
}

/// 对齐原版 markdown-it 的常用 GFM 扩展（表格、删除线、任务列表）与 typographer
fn export_body(text: &str) -> String {
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_SMART_PUNCTUATION;
    let parser = pulldown_cmark::Parser::new_ext(text, options);
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, parser);
    body
}

fn export_document(title: &str, text: &str) -> String {
    printable_html(title, &export_body(text))
}

/// 原版 `isMdPath`
fn is_md_path(path: &Path) -> bool {
    let lowered = path.to_string_lossy().to_ascii_lowercase();
    [".md", ".markdown", ".mdown", ".mkd", ".mkdn"]
        .iter()
        .any(|suffix| lowered.ends_with(suffix))
}

/// 原版 `formatBytes`：B / 1 位小数 KB / 2 位小数 MB
fn format_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / 1024.0 / 1024.0)
    }
}

/// 原版 `source.split('\n').length`
fn line_count(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count() + 1
}

/// 原版 Editor.vue `insertText`：替换当前选区（空选区即插入），光标落到插入内容之后
fn insert_at_cursor(text: &str, range: std::ops::Range<usize>, insert: &str) -> (String, usize) {
    let mut start = range.start.min(text.len());
    let mut end = range.end.min(text.len());
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(text.len() + insert.len());
    out.push_str(&text[..start]);
    out.push_str(insert);
    out.push_str(&text[end..]);
    (out, start + insert.len())
}

#[derive(Clone, Default)]
struct Document {
    text: String,
    saved_text: String,
    title: String,
    encoding: String,
    bytes: usize,
    headings: Vec<markdown::Heading>,
}

impl Document {
    fn dirty(&self) -> bool {
        self.text != self.saved_text
    }
}

const ACTION_RECENT_WIDTH: f32 = 72.;
const ACTION_NEW_WIDTH: f32 = 56.;
const ACTION_OPEN_WIDTH: f32 = 84.;
const ACTION_SAVE_WIDTH: f32 = 56.;
const ACTION_EXPORT_WIDTH: f32 = 72.;
const ACTION_GEAR_WIDTH: f32 = 32.;
const ACTION_GAP: f32 = 8.;
const TOOLBAR_PADDING: f32 = 14.;

/// 浮层右边缘到窗口右边缘的距离，使其对齐所属按钮的右边缘。
const EXPORT_POPOVER_RIGHT: f32 = TOOLBAR_PADDING + ACTION_GEAR_WIDTH + ACTION_GAP;
const RECENT_POPOVER_RIGHT: f32 = EXPORT_POPOVER_RIGHT
    + ACTION_EXPORT_WIDTH
    + ACTION_GAP
    + ACTION_SAVE_WIDTH
    + ACTION_GAP
    + ACTION_OPEN_WIDTH
    + ACTION_GAP
    + ACTION_NEW_WIDTH
    + ACTION_GAP;

fn toolbar_button(
    label: impl Into<String>,
    width: f32,
    primary: bool,
    disabled: bool,
) -> gpui::Div {
    let mut button = div()
        .w(px(width))
        .h(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(8.))
        .rounded(px(6.))
        .border_1()
        .text_xs()
        .cursor(if disabled {
            CursorStyle::Arrow
        } else {
            CursorStyle::PointingHand
        });
    button = if primary {
        button
            .bg(theme::primary())
            .border_color(theme::primary())
            .text_color(gpui::white())
    } else {
        button
            .bg(theme::bg_container())
            .border_color(theme::border())
            .text_color(theme::text())
    };
    if disabled {
        return button.opacity(0.45).child(label.into());
    }
    button
        .hover(|style| {
            if primary {
                style.opacity(0.9)
            } else {
                style
                    .bg(theme::control_item_bg_hover())
                    .border_color(theme::primary().opacity(0.35))
            }
        })
        .child(label.into())
}

/// 空状态里的 `.btn.btn-large` + `<kbd class="kbd">`：14px 字、10×20 内边距、
/// 右侧一个等宽小键帽。primary 走 `--accent` / 白字，键帽底色翻成半透明白。
fn large_button(label: String, kbd: &'static str, primary: bool) -> gpui::Div {
    let mut button = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(20.))
        .py(px(10.))
        .rounded(px(8.))
        .border_1()
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor(CursorStyle::PointingHand);
    button = if primary {
        button
            .bg(theme::primary())
            .border_color(theme::primary())
            .text_color(style::accent_fg())
    } else {
        button
            .bg(style::surface())
            .border_color(theme::border())
            .text_color(theme::text())
    };
    let chip = div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(3.))
        .ml(px(6.))
        .font_family(style::MONO)
        .text_size(px(10.))
        .opacity(0.8)
        .bg(if primary {
            gpui::white().opacity(0.2)
        } else {
            gpui::black().opacity(0.15)
        })
        .child(kbd);
    button
        .hover(move |hover| {
            if primary {
                hover
                    .bg(theme::primary_hover())
                    .border_color(theme::primary_hover())
            } else {
                hover
                    .bg(style::surface_hover())
                    .border_color(theme::primary())
            }
        })
        .child(label)
        .child(chip)
}

pub struct MarkdownTool {
    pub settings: Entity<Settings>,
    editor: Entity<TextArea>,
    editor_height: gpui::Pixels,
    current: Document,
    cache: HashMap<PathBuf, Document>,
    scroll: ScrollHandle,
    watcher: Arc<glyph_services::watch::FileWatcher>,
    focus_handle: FocusHandle,
    loading: bool,
    error: Option<String>,
    active_heading: Option<usize>,
    /// 大纲点击后等待滚动落地的目标下标。gpui 的滚动请求在下一帧 prepaint 才生效，
    /// 期间 top_item 仍是旧值，若照常同步高亮会把刚点中的条目冲掉。
    pending_jump: Option<usize>,
    pending_action: Option<PendingAction>,
    open_sequence: u64,
    save_sequence: u64,
    show_recent: bool,
    show_export: bool,
    show_settings: bool,
    toasts: Vec<ToastItem>,
}

impl MarkdownTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let editor = Self::build_editor(settings.clone(), px(520.), cx);
        let current_path = settings.read(cx).current_path.clone();
        let watcher = Arc::new(glyph_services::watch::FileWatcher::new());
        let mut this = Self {
            settings,
            editor,
            editor_height: px(520.),
            current: Document::default(),
            cache: HashMap::new(),
            scroll: ScrollHandle::new(),
            watcher,
            focus_handle: cx.focus_handle(),
            loading: false,
            error: None,
            active_heading: None,
            pending_jump: None,
            pending_action: None,
            open_sequence: 0,
            save_sequence: 0,
            show_recent: false,
            show_export: false,
            show_settings: false,
            toasts: Vec::new(),
        };
        if let Some(path) = current_path {
            this.open_path(path, cx);
        }
        this
    }

    fn build_editor(
        settings: Entity<Settings>,
        height: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> Entity<TextArea> {
        let entity = cx.entity();
        let font_size = settings.read(cx).editor_font_size;
        let language = settings.read(cx).language;
        cx.new(|cx| {
            let mut editor = TextArea::new(cx)
                .line_numbers(true)
                .current_line(true)
                .monospace()
                .tab_spaces(4)
                .text_size(font_size)
                .height(height)
                .padding(12., 12.)
                .variant(InputVariant::Borderless)
                .placeholder(tr(language, "markdown.empty"))
                .on_change(move |text, _, cx| {
                    entity.update(cx, |this, cx| this.on_text_change(text.to_string(), cx));
                });
            editor.set_highlighter(Some(markdown_highlighter()), cx);
            editor
        })
    }

    fn rebuild_editor(&mut self, text: String, cx: &mut Context<Self>) {
        self.editor = Self::build_editor(self.settings.clone(), self.editor_height, cx);
        self.editor
            .update(cx, |editor, cx| editor.set_text_silent(text, cx));
    }

    pub fn new_file(&mut self, cx: &mut Context<Self>) {
        if self.current.dirty() {
            self.pending_action = Some(PendingAction::New);
            cx.notify();
        } else {
            self.pick_new_path(cx);
        }
    }

    /// 原版 `newFile`：先弹出保存对话框，确定后创建带 `# Untitled` 的空文件并切换过去
    fn pick_new_path(&mut self, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title(tr(language, "dialog.newTitle"))
                        .add_filter("Markdown", &["md", "markdown"])
                        .set_file_name("untitled.md")
                        .save_file()
                })
                .await;
            let Some(path) = picked else {
                return;
            };
            let path_for_task = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(parent) = path_for_task.parent() {
                        std::fs::create_dir_all(parent).map_err(GlyphError::from)?;
                    }
                    std::fs::write(&path_for_task, b"# Untitled\n\n").map_err(GlyphError::from)?;
                    Ok::<_, GlyphError>(())
                })
                .await;
            let _ = entity.update(cx, |this, cx| match result {
                Ok(()) => this.fetch_path(path, true, cx),
                Err(error) => {
                    let language = this.settings.read(cx).language;
                    let message =
                        tr(language, "errors.newFailed").replace("{e}", &error.to_string());
                    this.error = Some(message);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn reset_to_blank(&mut self, cx: &mut Context<Self>) {
        self.open_sequence += 1;
        self.save_sequence += 1;
        self.loading = false;
        self.cache_current(cx);
        self.current = Document::default();
        self.rebuild_editor(String::new(), cx);
        self.active_heading = None;
        self.pending_jump = None;
        self.settings.update(cx, |settings, cx| {
            settings.current_path = None;
            settings.dirty = false;
            cx.notify();
        });
        self.error = None;
        cx.notify();
    }

    pub fn open_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr(self.settings.read(cx).language, "markdown.open").into()),
        });
        cx.spawn(async move |entity, cx| {
            let result = receiver.await;
            let failure = match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        let _ = entity.update(cx, |this, cx| this.open_path(path, cx));
                    }
                    return;
                }
                Ok(Ok(None)) => return,
                Ok(Err(error)) => error.to_string(),
                Err(error) => error.to_string(),
            };
            let _ = entity.update(cx, |this, cx| {
                let language = this.settings.read(cx).language;
                this.error = Some(tr(language, "errors.openFailed").replace("{e}", &failure));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !is_md_path(&path) {
            let language = self.settings.read(cx).language;
            self.error = Some(
                tr(language, "errors.notMarkdown").replace("{path}", &path.display().to_string()),
            );
            cx.notify();
            return;
        }
        if self.current.dirty() {
            self.pending_action = Some(PendingAction::Open(path));
            cx.notify();
        } else {
            self.fetch_path(path, false, cx);
        }
    }

    fn fetch_path(&mut self, path: PathBuf, force: bool, cx: &mut Context<Self>) {
        if !force
            && self.settings.read(cx).current_path.as_ref() == Some(&path)
            && !self.current.text.is_empty()
        {
            return;
        }
        self.open_sequence += 1;
        let request = self.open_sequence;
        self.error = None;
        if force {
            self.cache.remove(&path);
        } else {
            self.cache_current(cx);
            if let Some(document) = self.cache.get(&path).cloned() {
                self.current = document;
                self.rebuild_editor(self.current.text.clone(), cx);
                self.active_heading = Some(0);
                self.pending_jump = None;
                self.settings.update(cx, |settings, cx| {
                    settings.open_tab(&path);
                    settings.dirty = self.current.dirty();
                    cx.notify();
                });
                self.start_watch(path, cx);
                self.loading = false;
                cx.notify();
                return;
            }
        }
        self.loading = true;
        let path_for_task = path.clone();
        let (sender, receiver) = flume::unbounded();
        std::thread::spawn(move || {
            let _ = sender.send(markdown::render_file(
                &path_for_task,
                markdown::RenderOptions2::default(),
            ));
        });
        cx.spawn(async move |entity, cx| {
            let result = receiver
                .recv_async()
                .await
                .unwrap_or_else(|_| Err(GlyphError::Internal("Markdown 读取任务中断".into())));
            let _ = entity.update(cx, |this, cx| {
                if request != this.open_sequence {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(result) => {
                        this.current = Document {
                            text: result.content.clone(),
                            saved_text: result.content,
                            title: result.title,
                            encoding: result.encoding,
                            bytes: result.bytes,
                            headings: result.headings,
                        };
                        this.rebuild_editor(this.current.text.clone(), cx);
                        this.active_heading = Some(0);
                        this.pending_jump = None;
                        this.settings.update(cx, |settings, cx| {
                            settings.open_tab(&path);
                            settings.dirty = false;
                            cx.notify();
                        });
                        this.start_watch(path, cx);
                    }
                    Err(error) => {
                        // 原版 loadFile 出错时清空正文/标题/大纲，避免残留旧内容
                        this.cache.remove(&path);
                        this.current = Document::default();
                        this.rebuild_editor(String::new(), cx);
                        this.active_heading = None;
                        this.pending_jump = None;
                        this.settings.update(cx, |settings, cx| {
                            settings.dirty = false;
                            cx.notify();
                        });
                        this.set_error(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_html(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.settings.read(cx).current_path.clone() else {
            return;
        };
        let text = self.current.text.clone();
        let title = common::file_name(&path);
        let lower_title = title.to_ascii_lowercase();
        let default_name = if lower_title.ends_with(".md") {
            title[..title.len() - 3].to_string()
        } else {
            title.clone()
        };
        let (sender, receiver) = flume::unbounded();
        std::thread::spawn(move || {
            let result = (|| {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("HTML", &["html"])
                    .set_file_name(format!("{default_name}.html"))
                    .save_file()
                else {
                    return Ok::<_, GlyphError>(None);
                };
                let html = export_document(&title, &text);
                std::fs::write(&path, html).map_err(GlyphError::from)?;
                Ok(Some(path))
            })();
            let _ = sender.send(result);
        });
        cx.spawn(async move |entity, cx| {
            if let Ok(result) = receiver.recv_async().await {
                let _ = entity.update(cx, |this, cx| {
                    this.show_export = false;
                    match result {
                        Ok(Some(_)) => {
                            this.error = None;
                            this.toasts.push(
                                ToastItem::new(tr(
                                    this.settings.read(cx).language,
                                    "common.success",
                                ))
                                .success(),
                            );
                        }
                        Ok(None) => {}
                        Err(error) => {
                            let language = this.settings.read(cx).language;
                            let message = tr(language, "errors.exportFailed")
                                .replace("{e}", &error.to_string());
                            this.error = Some(message.clone());
                            this.toasts.push(ToastItem::new(message).danger());
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn request_close_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let dirty = if self.settings.read(cx).current_path.as_ref() == Some(&path) {
            self.current.dirty()
        } else {
            self.cache.get(&path).map(Document::dirty).unwrap_or(false)
        };
        if dirty {
            self.pending_action = Some(PendingAction::Close(path));
            cx.notify();
        } else {
            self.close_tab(path, cx);
        }
    }

    fn close_tab(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let was_current = self.settings.read(cx).current_path.as_ref() == Some(&path);
        if was_current {
            self.cache_current(cx);
            self.current = Document::default();
        }
        self.settings.update(cx, |settings, cx| {
            settings.close_tab(&path);
            cx.notify();
        });
        if was_current {
            if let Some(next) = self.settings.read(cx).current_path.clone() {
                self.fetch_path(next, false, cx);
            } else {
                self.reset_to_blank(cx);
            }
        }
        cx.notify();
    }

    fn confirm_pending_action(&mut self, cx: &mut Context<Self>) {
        match self.pending_action.take() {
            Some(PendingAction::New) => self.pick_new_path(cx),
            Some(PendingAction::Open(path)) => self.fetch_path(path, false, cx),
            Some(PendingAction::Close(path)) => self.close_tab(path, cx),
            Some(PendingAction::Reload(path)) => self.fetch_path(path, true, cx),
            None => {}
        }
        cx.notify();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.settings.read(cx).current_path.clone() {
            self.save_to(path, false, cx);
        } else {
            self.save_dialog(cx);
        }
    }

    fn save_dialog(&mut self, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let default_name = self
            .settings
            .read(cx)
            .current_path
            .as_deref()
            .map(common::file_name)
            .unwrap_or_else(|| "Markdown".to_string());
        cx.spawn(async move |entity, cx| {
            let path = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title(tr(language, "dialog.saveAsTitle"))
                        .add_filter("Markdown", &["md", "markdown"])
                        .set_file_name(&default_name)
                        .save_file()
                })
                .await;
            if let Some(path) = path {
                let _ = entity.update(cx, |this, cx| this.save_to(path, true, cx));
            }
        })
        .detach();
    }

    fn save_to(&mut self, path: PathBuf, save_as: bool, cx: &mut Context<Self>) {
        let text = self.current.text.clone();
        let saved_text = text.clone();
        let path_for_task = path.clone();
        let target_was_new = self.settings.read(cx).current_path.is_none();
        // 写盘前就设忽略窗口：notify 可能在写盘后立刻回调，晚于写盘再 note_saved 会漏掉自己的事件
        let watcher = self.watcher.clone();
        self.save_sequence += 1;
        let request = self.save_sequence;
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(parent) = path_for_task.parent() {
                        std::fs::create_dir_all(parent).map_err(GlyphError::from)?;
                    }
                    watcher.note_saved();
                    std::fs::write(&path_for_task, text.as_bytes()).map_err(GlyphError::from)?;
                    Ok::<_, GlyphError>(())
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                if let Some(document) = this.cache.get_mut(&path) {
                    document.saved_text = saved_text.clone();
                }
                if request != this.save_sequence {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(()) => {
                        let apply_to_current = this.settings.read(cx).current_path.as_ref()
                            == Some(&path)
                            || save_as
                            || target_was_new;
                        if apply_to_current {
                            this.current.saved_text = saved_text;
                            this.current.encoding = "UTF-8".into();
                            this.current.bytes = this.current.text.len();
                            let dirty = this.current.dirty();
                            this.settings.update(cx, |settings, cx| {
                                settings.open_tab(&path);
                                settings.dirty = dirty;
                                cx.notify();
                            });
                            this.start_watch(path, cx);
                        }
                        let language = this.settings.read(cx).language;
                        let bytes = format_bytes(this.current.bytes);
                        let message = tr(language, "reader.savedToast").replace("{bytes}", &bytes);
                        this.push_toast(ToastItem::new(message).success(), cx);
                    }
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        let pattern = if save_as {
                            "errors.saveAsFailed"
                        } else {
                            "reader.saveFailed"
                        };
                        let message = tr(language, pattern)
                            .replace("{msg}", &error.to_string())
                            .replace("{e}", &error.to_string());
                        this.set_error(message, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_watch(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (sender, receiver) = flume::unbounded();
        if let Err(error) = self.watcher.start(&path, sender) {
            self.error = Some(error);
            return;
        }
        cx.spawn(async move |entity, cx| {
            while receiver.recv_async().await.is_ok() {
                let updated = entity.update(cx, |this, cx| {
                    let Some(path) = this.settings.read(cx).current_path.clone() else {
                        return;
                    };
                    if this.current.dirty() {
                        if this.pending_action.is_none() {
                            this.pending_action = Some(PendingAction::Reload(path));
                        }
                    } else {
                        // 原版 Reader.vue：文件变动且无未保存改动时直接重新加载
                        this.fetch_path(path, true, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn cache_current(&mut self, cx: &Context<Self>) {
        if self.current.text.is_empty() && self.current.saved_text.is_empty() {
            return;
        }
        if let Some(path) = self.settings.read(cx).current_path.clone() {
            self.cache.insert(path, self.current.clone());
        }
    }

    fn on_text_change(&mut self, text: String, cx: &mut Context<Self>) {
        self.current.text = text;
        self.current.bytes = self.current.text.len();
        self.current.headings = markdown::extract_headings(&self.current.text);
        let dirty = self.current.dirty();
        self.settings.update(cx, |settings, cx| {
            settings.dirty = dirty;
            cx.notify();
        });
        cx.notify();
    }

    fn set_error(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        self.push_toast(ToastItem::new(error.to_string()).danger(), cx);
    }

    fn push_toast(&mut self, toast: ToastItem, cx: &mut Context<Self>) {
        self.toasts.push(toast);
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        cx.notify();
    }

    fn sync_editor_height(&mut self, window_height: gpui::Pixels, cx: &mut Context<Self>) {
        let chrome = if self.settings.read(cx).tabs.is_empty() {
            108.
        } else {
            148.
        };
        let height = px((f32::from(window_height) - chrome).max(120.));
        if (f32::from(height) - f32::from(self.editor_height)).abs() < 1. {
            return;
        }
        self.editor_height = height;
        self.rebuild_editor(self.current.text.clone(), cx);
    }

    fn render_editor(&self) -> AnyElement {
        div()
            .id("markdown-editor")
            .w_full()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .child(self.editor.clone())
            .into_any_element()
    }

    fn render_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let max_width = common::max_content_width(self.settings.read(cx).line_width);
        let sections = split_preview_sections(&self.current.text);
        // 大纲跟随滚动位置高亮：max_offset 为 0 说明预览尚未布局或内容未溢出
        let top = self.scroll.top_item();
        if self.pending_jump == Some(top) {
            self.pending_jump = None;
        } else if self.pending_jump.is_none()
            && self.scroll.max_offset().y > px(0.)
            && let Some(Some(heading)) = sections.get(top).map(|section| section.heading)
        {
            self.active_heading = Some(heading);
        }
        // gpui 的滚动范围只统计滚动容器的**直接子元素**：若把正文塞进一个被拉伸到
        // 视口高度的中间层，content_size 恒等于容器高度，滚动距离永远是 0。
        let mut container = div()
            .id("markdown-preview")
            .size_full()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .px(px(48.))
            .py(px(32.))
            .on_scroll(cx.listener(|this, _, _, _| this.pending_jump = None));
        for section in &sections {
            container = container.child(self.render_markdown_section(section, max_width, cx));
        }
        container.into_any_element()
    }

    fn render_markdown_section(
        &self,
        section: &PreviewSection,
        max_width: gpui::Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut container = div()
            .w_full()
            .max_w(max_width)
            .flex()
            .flex_col()
            .gap(px(16.));
        let mut paragraph = Vec::new();
        let flush = |lines: &mut Vec<String>, container: gpui::Div| {
            if lines.is_empty() {
                return container;
            }
            let text = lines.join("\n");
            lines.clear();
            container.child(self.markdown_segment(text, cx))
        };
        for line in &section.lines {
            if let Some((alt, source)) = parse_image_line(line) {
                container = flush(&mut paragraph, container);
                let decoded =
                    urlencoding::decode(&source).unwrap_or(std::borrow::Cow::Borrowed(&source));
                let path = PathBuf::from(decoded.as_ref());
                let image = if decoded.starts_with("http://")
                    || decoded.starts_with("https://")
                    || decoded.starts_with("data:")
                {
                    ImageView::new(decoded.as_ref().to_string())
                } else {
                    let base = self
                        .settings
                        .read(cx)
                        .current_path
                        .as_ref()
                        .and_then(|path| path.parent())
                        .unwrap_or_else(|| Path::new("."));
                    let path = if path.is_absolute() {
                        path
                    } else {
                        base.join(path)
                    };
                    ImageView::from_file(path)
                };
                container = container.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(image.fit_contain().w_full().max_h(px(480.)))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(alt),
                        ),
                );
            } else {
                paragraph.push(line.to_string());
            }
        }
        flush(&mut paragraph, container).into_any_element()
    }

    /// 大纲下标 → (预览滚动容器的子元素下标, 编辑器行号 1 基)
    fn locate_heading(&self, heading: usize) -> (usize, usize) {
        let sections = split_preview_sections(&self.current.text);
        match sections
            .iter()
            .position(|section| section.heading == Some(heading))
        {
            Some(child) => (child, sections[child].line + 1),
            None => (heading, heading + 1),
        }
    }

    fn markdown_segment(&self, text: String, cx: &Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        Markdown::new(text)
            .text_size(self.settings.read(cx).font_size.pixels())
            .code_copy_labels(tr(language, "common.copy"), tr(language, "common.copied"))
            .on_link(|url, _, _| {
                let _ = glyph_platform::system::open_url(url);
            })
            .into_any_element()
    }

    fn popup_panel(&self, right: gpui::Pixels) -> gpui::Div {
        div()
            .absolute()
            .right(right)
            .top(px(46.))
            .w(px(240.))
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::bg_elevated())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
    }

    fn render_recent_popover(&self, right: gpui::Pixels, cx: &Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        let panel = self.popup_panel(right);
        let recent = self.settings.read(cx).recent_files.clone();
        if recent.is_empty() {
            return panel
                .child(
                    div()
                        .w_full()
                        .p_3()
                        .text_center()
                        .text_sm()
                        .text_color(theme::text_secondary())
                        .child(tr(language, "recent.empty")),
                )
                .into_any_element();
        }
        // 原版 `.dropdown-item-wrap`：整行是「文件名 + ✕」两个按钮，✕ 只删记录、不打开文件
        let mut list = div().flex().flex_col().gap(px(1.));
        for (index, path) in recent.iter().enumerate() {
            let open_path = path.clone();
            let remove_path = path.clone();
            let row = div()
                .w_full()
                .flex()
                .items_center()
                .child(
                    div()
                        .id(ElementId::NamedInteger(
                            "md-recent-open".into(),
                            index as u64,
                        ))
                        .flex_1()
                        .min_w_0()
                        .px(px(10.))
                        .py(px(7.))
                        .rounded(px(5.))
                        .text_sm()
                        .text_color(theme::text())
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .cursor(CursorStyle::PointingHand)
                        .hover(|item| item.bg(style::surface_hover()))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.show_recent = false;
                                this.open_path(open_path.clone(), cx);
                            }),
                        )
                        .child(common::file_name(path)),
                )
                .child(
                    div()
                        .id(ElementId::NamedInteger(
                            "md-recent-remove".into(),
                            index as u64,
                        ))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .cursor(CursorStyle::PointingHand)
                        .hover(|x| x.text_color(style::error()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.settings.update(cx, |settings, cx| {
                                settings.remove_recent(&remove_path);
                                cx.notify();
                            });
                        }))
                        .child("✕"),
                );
            list = list.child(row);
        }
        panel
            .child(list)
            .child(
                div()
                    .id("md-recent-clear")
                    .w_full()
                    .mt_1()
                    .py(px(6.))
                    .border_t_1()
                    .border_color(theme::border())
                    .text_center()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .cursor(CursorStyle::PointingHand)
                    .hover(|clear| clear.text_color(style::error()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.clear_recent();
                            cx.notify();
                        });
                    }))
                    .child(tr(language, "recent.clearAll")),
            )
            .into_any_element()
    }

    /// 原版 `.dropdown-item`：整行左对齐、7×10 内边距、悬停 `--surface-hover`。
    fn dropdown_item(
        &self,
        id: &'static str,
        label: String,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .w_full()
            .px(px(10.))
            .py(px(7.))
            .rounded(px(5.))
            .text_sm()
            .text_color(theme::text())
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .cursor(CursorStyle::PointingHand)
            .hover(|item| item.bg(style::surface_hover()))
            .on_click(on_click)
            .child(label)
    }

    fn render_export_popover(&self, right: gpui::Pixels, cx: &Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        // 原版 `.dropdown` 只有两个裸按钮，没有标题；PDF 走系统打印（`window.print()`）
        self.popup_panel(right)
            .child(self.dropdown_item(
                "md-export-html",
                tr(language, "toolbar.exportHtml"),
                cx.listener(|this, _, _, cx| {
                    this.show_export = false;
                    this.export_html(cx);
                }),
            ))
            .child(self.dropdown_item(
                "md-export-pdf",
                tr(language, "toolbar.exportPdf"),
                cx.listener(|this, _, _, cx| {
                    this.show_export = false;
                    this.export_pdf(cx);
                }),
            ))
            .into_any_element()
    }

    /// 原版 `exportPdf` 就是 `window.print()`，gpui 没有打印栈：把同一份导出 HTML 落到临时
    /// 文件交给系统默认浏览器，用户在浏览器里 Ctrl+P 即可打印或存成 PDF。
    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let text = self.current.text.clone();
        let result = (|| -> Result<(), GlyphError> {
            let path = std::env::temp_dir().join("glyph-markdown-print.html");
            std::fs::write(&path, export_document("Markdown", &text))?;
            #[cfg(windows)]
            let mut launcher = {
                let mut command = std::process::Command::new("cmd");
                command.args(["/C", "start", ""]).arg(path.as_os_str());
                command
            };
            #[cfg(not(windows))]
            let mut launcher = {
                let mut command = std::process::Command::new("xdg-open");
                command.arg(&path);
                command
            };
            launcher.spawn().map_err(GlyphError::from)?;
            Ok(())
        })();
        match result {
            Ok(()) => self
                .toasts
                .push(ToastItem::new(tr(language, "markdown.printHint")).success()),
            Err(error) => {
                let message =
                    tr(language, "errors.exportFailed").replace("{e}", &error.to_string());
                self.error = Some(message.clone());
                self.toasts.push(ToastItem::new(message).danger());
            }
        }
        self.show_export = false;
        cx.notify();
    }

    /// 原版 `handleKeydown`（MarkdownTool.vue 228-255）。Ctrl+F 依赖预览内搜索，本壳没有该能力，
    /// 所以不绑这个键，免得按下去毫无反应。
    fn handle_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
        let shift = keystroke.modifiers.shift;
        let key = keystroke.key.as_str();
        if key == "f11" {
            let next = !self.settings.read(cx).immersive;
            self.settings.update(cx, |settings, cx| {
                settings.immersive = next;
                cx.notify();
            });
        } else if key == "escape" && self.settings.read(cx).immersive {
            self.settings.update(cx, |settings, cx| {
                settings.immersive = false;
                cx.notify();
            });
        } else if ctrl && !shift && key == "o" {
            self.open_dialog(cx);
        } else if ctrl && !shift && key == "n" {
            self.new_file(cx);
        } else if ctrl && !shift && key == "s" {
            self.save(cx);
        } else if ctrl && shift && key == "s" {
            self.save_dialog(cx);
        } else if ctrl && !shift && key == "e" {
            self.cycle_mode(cx);
        }
    }

    /// 原版 `cycleMode`：编辑 → 分栏 → 预览 → 编辑
    fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.settings.read(cx).mode {
            EditorMode::Edit => EditorMode::Split,
            EditorMode::Split => EditorMode::Preview,
            EditorMode::Preview => EditorMode::Edit,
        };
        self.settings.update(cx, |settings, cx| {
            settings.mode = next;
            cx.notify();
        });
    }

    fn render_settings_popover(&self, right: gpui::Pixels, cx: &Context<Self>) -> AnyElement {
        let font_size = self.settings.read(cx).font_size;
        let line_width = self.settings.read(cx).line_width;
        let mut font_row = div().flex().gap(px(4.));
        for (index, size) in [
            FontSize::Small,
            FontSize::Medium,
            FontSize::Large,
            FontSize::ExtraLarge,
        ]
        .into_iter()
        .enumerate()
        {
            let label = ["S", "M", "L", "XL"][index];
            let mut button = Button::new(label).secondary().small().on_click(cx.listener(
                move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.font_size = size;
                        cx.notify();
                    });
                },
            ));
            if font_size == size {
                button = button.primary();
            }
            font_row = font_row.child(button);
        }
        let mut width_row = div().flex().gap(px(4.));
        for (key, width) in [
            ("settings.width.compact", LineWidth::Compact),
            ("settings.width.standard", LineWidth::Standard),
            ("settings.width.wide", LineWidth::Wide),
        ] {
            let label = tr(self.settings.read(cx).language, key);
            let mut button = Button::new(label).secondary().small().on_click(cx.listener(
                move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.line_width = width;
                        cx.notify();
                    });
                },
            ));
            if line_width == width {
                button = button.primary();
            }
            width_row = width_row.child(button);
        }
        let language = self.settings.read(cx).language;
        let editor_font = self.settings.read(cx).editor_font_size;
        let immersive = self.settings.read(cx).immersive;
        let show_meta = self.settings.read(cx).show_meta;
        let mut editor_row = div().flex().gap(px(4.));
        for (label, delta) in [("A−", -1.0), ("A+", 1.0)] {
            editor_row = editor_row.child(Button::new(label).secondary().small().on_click(
                cx.listener(move |this, _, _, cx| {
                    let next = this.settings.read(cx).editor_font_size + delta;
                    this.settings.update(cx, |settings, cx| {
                        settings.set_editor_font_size(next);
                        cx.notify();
                    });
                }),
            ));
        }
        self.popup_panel(right)
            .child(common::field_label(tr(
                language,
                "settings.previewFontSize",
            )))
            .child(font_row)
            .child(common::field_label(tr(language, "settings.lineWidth")))
            .child(width_row)
            .child(common::field_label(format!(
                "{}: {}px",
                tr(language, "settings.editorFontSize"),
                editor_font as i32
            )))
            .child(editor_row)
            .child(common::field_label(tr(language, "settings.immersive")))
            .child(
                Button::new(format!(
                    "F11 {}",
                    tr(
                        language,
                        if immersive {
                            "settings.on"
                        } else {
                            "settings.off"
                        }
                    )
                ))
                .secondary()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    let next = !this.settings.read(cx).immersive;
                    this.settings.update(cx, |settings, cx| {
                        settings.immersive = next;
                        cx.notify();
                    });
                })),
            )
            .child(common::field_label(tr(language, "settings.metaPanel")))
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child({
                        let mut button = Button::new(tr(language, "settings.on"))
                            .secondary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.show_meta = true;
                                    cx.notify();
                                });
                            }));
                        if show_meta {
                            button = button.primary();
                        }
                        button
                    })
                    .child({
                        let mut button = Button::new(tr(language, "settings.off"))
                            .secondary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.show_meta = false;
                                    cx.notify();
                                });
                            }));
                        if !show_meta {
                            button = button.primary();
                        }
                        button
                    }),
            )
            .into_any_element()
    }

    fn render_toc(&self, cx: &Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        let mut toc = div()
            .id("markdown-toc")
            .w(px(220.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(2.))
            .py(px(24.))
            .px(px(16.))
            .border_r_1()
            .border_color(theme::border())
            .bg(style::surface())
            .overflow_y_scroll()
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_secondary())
                    .mb(px(12.))
                    .child(tr(language, "markdown.outline")),
            );
        if self.current.headings.is_empty() {
            toc = toc.child(
                div()
                    .text_sm()
                    .text_color(theme::text_secondary())
                    .child("—"),
            );
        } else {
            for (index, heading) in self.current.headings.iter().enumerate() {
                let selected = self.active_heading == Some(index);
                let heading_label = heading.text.clone();
                let mut row = div()
                    .id(ElementId::Name(format!("heading-{index}").into()))
                    .w_full()
                    .flex()
                    .flex_shrink_0()
                    .items_start()
                    .min_h(px(28.))
                    .pl(px(match heading.level {
                        1 => 8.,
                        2 => 20.,
                        _ => 32.,
                    }))
                    .pr(px(8.))
                    .rounded(px(4.))
                    .border_l_2()
                    .border_color(if selected {
                        theme::primary()
                    } else {
                        gpui::transparent_black()
                    })
                    .text_size(if heading.level >= 3 { px(12.) } else { px(13.) })
                    .text_color(if selected {
                        theme::primary()
                    } else {
                        theme::text_secondary()
                    })
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.active_heading = Some(index);
                            let (child, line) = this.locate_heading(index);
                            this.editor
                                .update(cx, |editor, cx| editor.scroll_to_line(line, cx));
                            if this.settings.read(cx).mode != EditorMode::Edit {
                                this.scroll.scroll_to_top_of_item(child);
                                this.pending_jump = Some(child);
                            }
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .whitespace_normal()
                            .line_height(px(20.))
                            .py(px(4.))
                            .child(heading_label),
                    );
                if selected {
                    row = row
                        .bg(theme::fill_secondary())
                        .font_weight(gpui::FontWeight::MEDIUM);
                } else {
                    row = row.hover(|style| {
                        style
                            .bg(theme::control_item_bg_hover())
                            .text_color(theme::text())
                    });
                }
                toc = toc.child(row);
            }
        }
        toc.into_any_element()
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        let title = if !self.current.title.is_empty() {
            self.current.title.clone()
        } else {
            self.settings
                .read(cx)
                .current_path
                .as_deref()
                .map(common::file_name)
                .unwrap_or_else(|| tr(language, "markdown.untitled"))
        };
        let mode = self.settings.read(cx).mode;
        let mode_label = tr(
            language,
            match mode {
                EditorMode::Edit => "markdown.edit",
                EditorMode::Preview => "markdown.preview",
                EditorMode::Split => "markdown.split",
            },
        );
        // TextArea 没有光标移动回调，行号随正文变化/重绘时更新
        let cursor_line = self.editor.read(cx).caret().0;
        let rows = [
            (
                tr(language, "reader.size"),
                format_bytes(self.current.bytes),
            ),
            (
                tr(language, "reader.encoding"),
                self.current.encoding.clone(),
            ),
            (
                tr(language, "reader.headings"),
                self.current.headings.len().to_string(),
            ),
            (
                tr(language, "reader.lines"),
                line_count(&self.current.text).to_string(),
            ),
            (tr(language, "reader.mode"), mode_label),
            (tr(language, "reader.cursor"), format!("L{cursor_line}")),
        ];
        // 原版 `.meta-panel`：240px 右栏，24×16 内边距
        div()
            .id("markdown-sidebar")
            .w(px(240.))
            .flex_shrink_0()
            .border_l_1()
            .border_color(theme::border())
            .bg(style::surface())
            .flex()
            .flex_col()
            .px(px(16.))
            .py(px(24.))
            .overflow_y_scroll()
            .child(
                div()
                    .flex_shrink_0()
                    .mb(px(16.))
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .whitespace_normal()
                    .child(title),
            )
            .children(rows.into_iter().map(|(label, value)| {
                div()
                    .flex_shrink_0()
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(theme::border())
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme::text_secondary())
                            .child(label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .font_family(style::MONO)
                            .text_color(theme::text())
                            .text_right()
                            .whitespace_normal()
                            .child(value),
                    )
            }))
            .into_any_element()
    }
}

/// 预览切片：一节对应滚动容器的一个直接子元素，标题节可被精确定位。
#[derive(Clone)]
struct PreviewSection {
    /// 该节在 `Document::headings` 中的下标；首个标题之前的前言为 `None`
    heading: Option<usize>,
    /// 节首行在正文中的行号（0 基）
    line: usize,
    lines: Vec<String>,
}

/// 与 `glyph_services::markdown::extract_headings` 的识别口径保持一致。
fn heading_level(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('#') {
        return None;
    }
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    if !(1..=3).contains(&level) || trimmed[level..].trim_end().is_empty() {
        return None;
    }
    Some(level)
}

fn split_preview_sections(text: &str) -> Vec<PreviewSection> {
    let mut sections: Vec<PreviewSection> = Vec::new();
    let mut headings = 0usize;
    let mut in_code = false;
    for (line_index, line) in text.lines().enumerate() {
        let fence = line.trim_start().starts_with("```");
        let is_heading = !in_code && !fence && heading_level(line).is_some();
        if is_heading {
            sections.push(PreviewSection {
                heading: Some(headings),
                line: line_index,
                lines: Vec::new(),
            });
            headings += 1;
        } else {
            if sections.is_empty() {
                sections.push(PreviewSection {
                    heading: None,
                    line: line_index,
                    lines: Vec::new(),
                });
            }
            if fence {
                in_code = !in_code;
            }
        }
        if let Some(section) = sections.last_mut() {
            section.lines.push(line.to_string());
        }
    }
    // 空白前言会与大纲下标错位，直接丢弃
    sections.retain(|section| section.lines.iter().any(|line| !line.trim().is_empty()));
    sections
}

fn parse_image_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    let rest = line.strip_prefix("![")?;
    let end = rest.find("](")?;
    let alt = rest[..end].to_string();
    let source = rest[end + 2..].strip_suffix(')')?.to_string();
    Some((alt, source))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MdTokenKind {
    Plain,
    Heading,
    Bold,
    Code,
    Link,
}

/// 把一行 Markdown 切成**首尾相接、无空洞**的字节区间。
///
/// TextArea 会把这些区间原样转成 `TextRun`，而 gpui 的 DirectWrite 排版按字节累加
/// `run.len` 去切字符串：只要区间之和小于行长，后续边界就会整体漂移到多字节字符中间，
/// 直接 panic 掉进程。所以这里保证「每个字节恰好被覆盖一次」。
fn markdown_tokens(line: &str) -> Vec<(std::ops::Range<usize>, MdTokenKind)> {
    let mut tokens = Vec::new();
    if line.trim_start().starts_with('#') {
        tokens.push((0..line.len(), MdTokenKind::Heading));
        return tokens;
    }
    let mut index = 0;
    while index < line.len() {
        let rest = &line[index..];
        let marker = if rest.starts_with("**") {
            "**"
        } else if rest.starts_with('`') {
            "`"
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            ""
        } else {
            let step = rest.chars().next().map(char::len_utf8).unwrap_or(1);
            let plain_start = index;
            index += step;
            while index < line.len() {
                let next = &line[index..];
                let stop = next.starts_with("**")
                    || next.starts_with('`')
                    || next.starts_with("http://")
                    || next.starts_with("https://");
                if stop {
                    break;
                }
                index += next.chars().next().map(char::len_utf8).unwrap_or(1);
            }
            tokens.push((plain_start..index, MdTokenKind::Plain));
            continue;
        };
        let end = if marker.is_empty() {
            index + rest.find(char::is_whitespace).unwrap_or(rest.len())
        } else {
            match line[index + marker.len()..].find(marker) {
                // 闭合：整段（含标记）一起着色
                Some(offset) => index + marker.len() + offset + marker.len(),
                // 未闭合：只吞掉标记本身，剩下的继续走普通文本
                None => index + marker.len(),
            }
        };
        let kind = if marker.is_empty() {
            MdTokenKind::Link
        } else if marker == "**" {
            MdTokenKind::Bold
        } else {
            MdTokenKind::Code
        };
        tokens.push((index..end, kind));
        index = end;
    }
    tokens
}

fn markdown_highlighter() -> gpui_widgets::text_area::Highlighter {
    Rc::new(|line: &str| {
        markdown_tokens(line)
            .into_iter()
            .map(|(range, kind)| {
                let (color, bold) = match kind {
                    MdTokenKind::Plain => (theme::text(), false),
                    MdTokenKind::Heading => (theme::primary(), true),
                    MdTokenKind::Bold => (theme::text(), true),
                    MdTokenKind::Code => (theme::success(), false),
                    MdTokenKind::Link => (theme::link(), false),
                };
                gpui_widgets::text_area::CodeToken::new(range, color).bold(bold)
            })
            .collect()
    })
}

impl Focusable for MarkdownTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MarkdownTool {
    fn consume_pending_insert(&mut self, cx: &mut Context<Self>) {
        let pending = self.settings.read(cx).pending_insert.clone();
        if pending.is_empty() {
            return;
        }
        let (text, caret) = {
            let editor = self.editor.read(cx);
            insert_at_cursor(editor.text(), editor.selection(), &pending)
        };
        self.current.text = text;
        self.current.bytes = self.current.text.len();
        self.current.headings = markdown::extract_headings(&self.current.text);
        let dirty = self.current.dirty();
        self.editor.update(cx, |editor, cx| {
            editor.set_text_silent(self.current.text.clone(), cx);
            editor.set_caret(caret, cx);
        });
        self.settings.update(cx, |settings, cx| {
            settings.pending_insert.clear();
            settings.dirty = dirty;
            cx.notify();
        });
        cx.notify();
    }

    /// 原版 `.empty-state`（MarkdownTool.vue 420-458）：72px 线性文件图标、标题、
    /// 两个带 `<kbd>` 提示的大按钮、拖拽说明，最后是最近打开列表。
    fn render_empty_state(&self, language: Language, cx: &Context<Self>) -> gpui::Div {
        let panel = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .text_color(theme::text_secondary())
            .child(
                div()
                    .mb(px(8.))
                    // 原版 `.empty-icon`：`--accent` 上盖 0.6 透明度，stroke-width 1.5
                    .child(common::line_icon_stroke(
                        "M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM13 3v6h6M8 13h6M8 16h4",
                        72.,
                        theme::primary().opacity(0.6),
                        1.5,
                    )),
            )
            .child(
                div()
                    .text_size(px(30.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(tr(language, "tools.markdown")),
            )
            .child(
                div()
                    .text_sm()
                    .mb(px(8.))
                    .child(tr(language, "empty.subtitle")),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(
                        large_button(tr(language, "empty.openFile"), "Ctrl+O", true).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.open_dialog(cx)),
                        ),
                    )
                    .child(
                        large_button(tr(language, "empty.newFile"), "Ctrl+N", false).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.new_file(cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .opacity(0.7)
                    .child(tr(language, "empty.dragHint")),
            );
        let recent = self.settings.read(cx).recent_files.clone();
        if recent.is_empty() {
            return panel;
        }
        // gpui 没有 text-transform，英文的 `RECENT` 在 Rust 侧大写（中文大写是空操作）
        let mut block = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .mt(px(16.))
            .max_w(px(420.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_secondary())
                    .mb(px(4.))
                    .child(tr(language, "empty.recent").to_uppercase()),
            );
        for (index, path) in recent.iter().enumerate() {
            let path = path.clone();
            let label = common::file_name(&path);
            block = block.child(
                div()
                    .id(ElementId::NamedInteger(
                        "md-empty-recent".into(),
                        index as u64,
                    ))
                    .max_w_full()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme::primary())
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|item| item.bg(style::surface()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_path(path.clone(), cx);
                    }))
                    .child(label),
            );
        }
        panel.child(block)
    }
}

impl Render for MarkdownTool {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.consume_pending_insert(cx);
        // 快捷键监听挂在根 div 上，而 gpui 只沿「焦点所在节点 → 祖先」这条路径派发按键。
        // 焦点不在本工具子树里时先抓过来，否则 Ctrl+O / F11 这类按键根本到不了 handle_key。
        let focus = self.focus_handle(cx);
        if !focus.contains_focused(window, cx) {
            focus.focus(window, cx);
        }
        let language = self.settings.read(cx).language;
        self.sync_editor_height(window.viewport_size().height, cx);
        let mode = self.settings.read(cx).mode;
        let mode_width = 120.;
        let mode_padding = 8.;
        let show_meta = self.settings.read(cx).show_meta;
        // 原版 F11：`header` 与 `footer` 用 `v-show="!settings.immersive"` 隐藏，大纲/信息面板同时收起
        let immersive = self.settings.read(cx).immersive;
        let tabs = self.settings.read(cx).tabs.clone();
        let current_path = self.settings.read(cx).current_path.clone();
        let title = current_path
            .as_deref()
            .map(common::file_name)
            // 原版 `currentTitle` 在无路径时回落到工具名，而不是「未命名」
            .unwrap_or_else(|| tr(language, "tools.markdown"));
        let mode_control = {
            let labels = [
                tr(language, "markdown.edit"),
                tr(language, "markdown.split"),
                tr(language, "markdown.preview"),
            ];
            let mut control = div()
                .flex()
                .w(px(mode_width))
                .h(px(28.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::border())
                .overflow_hidden();
            for (index, label) in labels.into_iter().enumerate() {
                let selected = match mode {
                    EditorMode::Edit => index == 0,
                    EditorMode::Split => index == 1,
                    EditorMode::Preview => index == 2,
                };
                let mut item = div()
                    .id(ElementId::Name(format!("markdown-mode-{index}").into()))
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(mode_padding))
                    .text_xs()
                    .cursor(CursorStyle::PointingHand)
                    .bg(if selected {
                        theme::primary()
                    } else {
                        theme::bg()
                    })
                    .text_color(if selected {
                        gpui::white()
                    } else {
                        theme::text_secondary()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            let mode = match index {
                                0 => EditorMode::Edit,
                                1 => EditorMode::Split,
                                _ => EditorMode::Preview,
                            };
                            this.settings.update(cx, |settings, cx| {
                                settings.mode = mode;
                                cx.notify();
                            });
                        }),
                    )
                    .child(label);
                if index > 0 {
                    item = item.border_l_1().border_color(theme::border());
                }
                control = control.child(item);
            }
            control
        };

        let dirty = self.settings.read(cx).dirty;
        let toolbar_left = div()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .max_w(px(260.))
                    .min_w_0()
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(title),
            );
        let toolbar_left = if dirty {
            toolbar_left.child(div().text_xs().text_color(theme::primary()).child("●"))
        } else {
            toolbar_left
        };
        let toolbar_actions = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                toolbar_button(
                    format!("{} ▾", tr(language, "toolbar.recent")),
                    ACTION_RECENT_WIDTH,
                    false,
                    false,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.show_recent = !this.show_recent;
                        this.show_export = false;
                        this.show_settings = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                toolbar_button(tr(language, "markdown.new"), ACTION_NEW_WIDTH, false, false)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.new_file(cx)),
                    ),
            )
            .child(
                toolbar_button(
                    tr(language, "markdown.open"),
                    ACTION_OPEN_WIDTH,
                    true,
                    false,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.open_dialog(cx)),
                ),
            )
            .child(
                toolbar_button(
                    tr(language, "markdown.save"),
                    ACTION_SAVE_WIDTH,
                    false,
                    !dirty,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if !dirty {
                            return;
                        }
                        this.save(cx);
                    }),
                ),
            )
            .child(
                toolbar_button(
                    format!("{} ▾", tr(language, "toolbar.export")),
                    ACTION_EXPORT_WIDTH,
                    false,
                    current_path.is_none(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.settings.read(cx).current_path.is_none() {
                            return;
                        }
                        this.show_export = !this.show_export;
                        this.show_recent = false;
                        this.show_settings = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                toolbar_button("", ACTION_GEAR_WIDTH, false, false)
                    .px(px(0.))
                    .child(common::line_icon(
                        "M4 7h10M18 7h2M4 17h2M10 17h10M14 4v6M8 14v6",
                        15.,
                        theme::text_secondary(),
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.show_settings = !this.show_settings;
                            this.show_recent = false;
                            this.show_export = false;
                            cx.notify();
                        }),
                    ),
            );
        let toolbar_left = toolbar_left
            .child(div().ml(px(8.)).child(mode_control))
            .child(div().flex_1().min_w_0())
            .child(toolbar_actions);
        let toolbar = div()
            .w_full()
            .h(px(46.))
            .min_w_0()
            .relative()
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(14.))
            .border_b_1()
            .border_color(theme::border())
            .bg(theme::bg_container())
            .child(toolbar_left);

        let mut root = div()
            .id("md-tool")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme::bg_container())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            // 原版在 window 上挂 keydown（MarkdownTool.vue 228-255）；这里挂在根 div 上，
            // 焦点在编辑器里时按键会冒泡到这里
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.handle_key(event, cx);
            }))
            .when(!immersive, |root| root.child(toolbar));

        if !tabs.is_empty() {
            // 原版 `.tab-bar` / `.tab`：`--bg` 轨道 + 2px 下划线选中 + 脏点 + ✕，末尾 `+` 新建
            let mut bar = div()
                .w_full()
                .h(px(34.))
                .flex_shrink_0()
                .flex()
                .items_end()
                .gap(px(2.))
                .px(px(8.))
                .border_b_1()
                .border_color(theme::border())
                .bg(style::bg());
            for (index, path) in tabs.iter().enumerate() {
                let path = path.clone();
                let close_path = path.clone();
                let selected = current_path.as_ref() == Some(&path);
                let dirty = if selected {
                    self.current.dirty()
                } else {
                    self.cache.get(&path).map(Document::dirty).unwrap_or(false)
                };
                let mut tab = div()
                    .id(ElementId::NamedInteger("md-tab".into(), index as u64))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .max_w(px(180.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .text_size(px(12.))
                    .cursor(CursorStyle::PointingHand)
                    .border_b_2()
                    .child(div().truncate().child(common::file_name(&path)))
                    .when(dirty, |tab| {
                        tab.child(
                            div()
                                .text_size(px(10.))
                                .text_color(theme::primary())
                                .child("●"),
                        )
                    })
                    .child(
                        div()
                            .id(ElementId::NamedInteger("md-tab-close".into(), index as u64))
                            .px(px(2.))
                            .rounded(px(3.))
                            .text_size(px(11.))
                            .cursor(CursorStyle::PointingHand)
                            .text_color(theme::text_secondary())
                            .child("✕")
                            .hover(|close| close.bg(style::error()).text_color(gpui::white()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // 原版是 `@click.stop`：不掐掉冒泡，外层 tab 的点击会把这个标签重新打开
                                cx.stop_propagation();
                                this.request_close_tab(close_path.clone(), cx);
                            })),
                    );
                tab = if selected {
                    tab.bg(style::surface())
                        .text_color(theme::text())
                        .border_color(theme::primary())
                } else {
                    tab.text_color(theme::text_secondary())
                        .border_color(gpui::transparent_black())
                        .hover(|tab| tab.bg(style::surface()).text_color(theme::text()))
                };
                bar = bar.child(tab.on_click(cx.listener(move |this, _, _, cx| {
                    this.open_path(path.clone(), cx);
                })));
            }
            bar = bar.child(
                div()
                    .id("md-tab-new")
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(4.))
                    .text_size(px(16.))
                    .cursor(CursorStyle::PointingHand)
                    .text_color(theme::text_secondary())
                    .child("+")
                    .hover(|plus| plus.bg(style::surface_hover()).text_color(theme::text()))
                    .on_click(cx.listener(|this, _, _, cx| this.new_file(cx))),
            );
            root = root.child(bar);
        }

        // 工具栏 46 + 1px 分隔线，标签栏 34：正文再往上叠就会盖住标签栏，✕ 点不动
        let header_h = if immersive { 0.0 } else { 47.0 };
        let body_top = px(header_h + if tabs.is_empty() { 0.0 } else { 34.0 });
        let mut body = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(if immersive { 0.0 } else { 24.0 }))
            .top(body_top)
            .min_w_0();
        if tabs.is_empty() {
            // 原版 `v-if="!settings.tabs.length"` 的空状态整块占住 main，大纲/编辑器/元信息面板都不渲染
            body = body.child(self.render_empty_state(language, cx));
        } else {
            body = body
                .flex()
                .when(!immersive, |body| body.child(self.render_toc(cx)));
            match mode {
                EditorMode::Edit => {
                    body = body.child(div().flex_1().min_w_0().child(self.render_editor()))
                }
                EditorMode::Preview => {
                    body = body.child(div().flex_1().min_w_0().child(self.render_preview(cx)))
                }
                EditorMode::Split => {
                    body = body
                        .child(div().flex_1().min_w_0().child(self.render_editor()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .border_l_1()
                                .border_color(theme::border())
                                .child(self.render_preview(cx)),
                        );
                }
            }
            if show_meta && !immersive {
                body = body.child(self.render_sidebar(cx));
            }
        }
        root = root.child(body);
        if self.show_recent {
            root = root.child(self.render_recent_popover(px(RECENT_POPOVER_RIGHT), cx));
        }
        if self.show_export {
            root = root.child(self.render_export_popover(px(EXPORT_POPOVER_RIGHT), cx));
        }
        if self.show_settings {
            root = root.child(self.render_settings_popover(px(TOOLBAR_PADDING), cx));
        }
        if self.pending_action.is_some() {
            let entity = cx.entity();
            let confirm_message = match self.pending_action {
                Some(PendingAction::Reload(_)) => tr(language, "reader.fileChangedDirty"),
                _ => tr(language, "confirm.discard"),
            };
            root = root.child(
                Modal::new(tr(language, "confirm.title"))
                    .on_close(move |_, cx| {
                        entity.update(cx, |this, cx| {
                            this.pending_action = None;
                            cx.notify();
                        });
                    })
                    .child(confirm_message)
                    .footer(
                        div()
                            .flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new(tr(language, "common.cancel"))
                                    .secondary()
                                    .on_click({
                                        let entity = cx.entity();
                                        move |_, _, cx| {
                                            entity.update(cx, |this, cx| {
                                                this.pending_action = None;
                                                cx.notify();
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Button::new(tr(language, "confirm.discardButton"))
                                    .danger()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm_pending_action(cx);
                                    })),
                            ),
                    ),
            );
        }
        let status_path = current_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| tr(language, "status.noFile"));
        let status_mode = tr(
            language,
            match mode {
                EditorMode::Edit => "markdown.edit",
                EditorMode::Preview => "markdown.preview",
                EditorMode::Split => "markdown.split",
            },
        );
        root = root.when(!immersive, |root| {
            root.child(
                div()
                    .mt_auto()
                    .h(px(24.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(14.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(theme::border())
                    .bg(style::surface())
                    .text_size(px(11.))
                    .font_family(style::MONO)
                    .text_color(theme::text_secondary())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(status_path),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .when(dirty, |span| span.text_color(theme::primary()))
                            .child(if dirty {
                                tr(language, "status.unsaved")
                            } else if current_path.is_some() {
                                tr(language, "status.saved")
                            } else {
                                String::new()
                            }),
                    )
                    .child(div().flex_shrink_0().child(status_mode)),
            )
        });

        if self.loading {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(gpui::black().opacity(0.2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .p_4()
                            .rounded_lg()
                            .bg(theme::bg_elevated())
                            .child(tr(language, "common.loading")),
                    ),
            );
        }
        if let Some(error) = &self.error {
            let error = error.clone();
            // 原版 `.error-banner`：底部居中、实心红底白字、带 ✕ 关闭
            root = root.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(16.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("md-error-banner")
                            .max_w(window.viewport_size().width * 0.8)
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(16.))
                            .py(px(10.))
                            .rounded(px(6.))
                            .bg(style::error())
                            .text_color(gpui::white())
                            .text_size(px(13.))
                            .child("⚠")
                            .child(error)
                            .child(
                                div()
                                    .id("md-error-close")
                                    .px(px(4.))
                                    .opacity(0.8)
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|style| style.opacity(1.))
                                    .child("✕")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.error = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        if !self.toasts.is_empty() {
            root = root.child(ToastStack::new(self.toasts.clone()).on_close(cx.listener(
                |this, index, _, cx| {
                    if *index < this.toasts.len() {
                        this.toasts.remove(*index);
                    }
                    cx.notify();
                },
            )));
        }
        let _ = title;
        root
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        MdTokenKind, PreviewSection, export_document, format_bytes, heading_level,
        insert_at_cursor, is_md_path, line_count, markdown_tokens, split_preview_sections,
    };

    fn outline(sections: &[PreviewSection]) -> Vec<usize> {
        sections
            .iter()
            .filter_map(|section| section.heading)
            .collect()
    }

    #[test]
    fn preview_sections_align_with_outline() {
        let text = "前言段落\n\n# 一级\n内容\n## 二级\n内容\n#### 四级不入大纲\n内容\n";
        let sections = split_preview_sections(text);
        assert_eq!(outline(&sections), vec![0, 1]);
        assert_eq!(sections[0].heading, None);
        // 四级标题并入上一节，否则大纲下标会和滚动子元素下标错位
        assert_eq!(sections[2].line, 4);
        assert!(
            sections[2]
                .lines
                .iter()
                .any(|line| line.starts_with("#### 四级不入大纲"))
        );
    }

    #[test]
    fn code_fence_hides_hash_lines() {
        let sections = split_preview_sections("# 真标题\n```\n# 假标题\n```\n正文\n");
        assert_eq!(outline(&sections), vec![0]);
        assert_eq!(sections.len(), 1);
    }

    #[test]
    fn blank_preamble_is_dropped() {
        let sections = split_preview_sections("\n# 标题\n正文\n");
        assert_eq!(outline(&sections), vec![0]);
        assert_eq!(sections.len(), 1);
    }

    #[test]
    fn heading_level_covers_one_to_three() {
        assert_eq!(heading_level("##   "), None);
        assert_eq!(heading_level("### 三级"), Some(3));
    }

    fn assert_tiles_line(line: &str) {
        let tokens = markdown_tokens(line);
        let mut cursor = 0;
        for (range, _) in &tokens {
            assert!(
                range.start >= cursor,
                "overlap/gap at {range:?} of {line:?}"
            );
            assert!(
                line.is_char_boundary(range.start) && line.is_char_boundary(range.end),
                "boundary {range:?} splits a char in {line:?}"
            );
            cursor = range.end;
        }
        assert_eq!(cursor, line.len(), "uncovered tail in {line:?}");
    }

    #[test]
    fn highlight_tokens_always_tile_the_line() {
        // run 长度之和一旦小于行长，gpui 的字节游标就会漂到多字节字符中间并 panic
        for line in [
            "",
            "纯文本",
            "  # 带缩进的标题",
            "a**b",
            "`x",
            "**",
            "见 https://example.com、后面没有空格",
            "> `search_path` 路由（详见 `ARCHITECTURE_AS_IS.md` 第二节）。本文的**目标模型、后续改造",
            "| 1   | DB 迁移  | 新增 `V19__package_max_shops.sql`（platform `docs` 目录） |",
            "正文\r",
        ] {
            assert_tiles_line(line);
        }
    }

    #[test]
    fn unclosed_marker_no_longer_drops_bytes() {
        assert_eq!(
            markdown_tokens("a**b"),
            vec![
                (0..1, MdTokenKind::Plain),
                (1..3, MdTokenKind::Bold),
                (3..4, MdTokenKind::Plain),
            ]
        );
    }

    #[test]
    fn closed_marker_colors_whole_span() {
        assert_eq!(
            markdown_tokens("前**粗**后"),
            vec![
                (0..3, MdTokenKind::Plain),
                (3..10, MdTokenKind::Bold),
                (10..13, MdTokenKind::Plain),
            ]
        );
        assert_eq!(
            markdown_tokens("# 标题"),
            vec![(0..8, MdTokenKind::Heading)]
        );
    }

    #[test]
    fn is_md_path_matches_legacy_regex() {
        for path in [
            "a.md",
            "A.MD",
            r"D:\notes\x.markdown",
            "x.mdown",
            "x.mkd",
            "x.mkdn",
            ".md",
        ] {
            assert!(is_md_path(Path::new(path)), "{path} should be markdown");
        }
        for path in ["a.txt", "a.md.bak", "md", "a.md/", "a.markdownx", ""] {
            assert!(
                !is_md_path(Path::new(path)),
                "{path} should not be markdown"
            );
        }
    }

    #[test]
    fn format_bytes_and_line_count_match_legacy() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.00 MB");
        assert_eq!(format_bytes(1024 * 1024 * 3 / 2), "1.50 MB");

        assert_eq!(line_count(""), 1);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\n"), 2);
        assert_eq!(line_count("a\nb\nc"), 3);
    }

    #[test]
    fn insert_at_cursor_replaces_selection_and_moves_caret() {
        // 空选区即插入
        let (text, caret) = insert_at_cursor("ab", 1..1, "XY");
        assert_eq!((text.as_str(), caret), ("aXYb", 3));
        // 替换选区
        let (text, caret) = insert_at_cursor("hello world", 6..11, "there");
        assert_eq!((text.as_str(), caret), ("hello there", 11));
        // 空文本
        let (text, caret) = insert_at_cursor("", 0..0, "中文");
        assert_eq!((text.as_str(), caret), ("中文", 6));
        // 越界区间夹到末尾
        let (text, caret) = insert_at_cursor("ab", 5..9, "!");
        assert_eq!((text.as_str(), caret), ("ab!", 3));
        // 倒序区间视为正向
        let (start, end) = (3usize, 1usize);
        let (text, caret) = insert_at_cursor("abcd", start..end, "-");
        assert_eq!((text.as_str(), caret), ("a-d", 2));
        // 落在多字节字符中间的偏移回退到字符边界，不 panic
        let (text, caret) = insert_at_cursor("汉字", 1..1, "x");
        assert_eq!((text.as_str(), caret), ("x汉字", 1));
    }

    #[test]
    fn export_document_wraps_body_with_legacy_css_and_gfm() {
        let html = export_document(
            "note.md",
            "# 标题\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n~~删~~\n\n- [x] 完成\n\n---\n",
        );
        assert!(html.starts_with(
            "<!DOCTYPE html><html lang=\"zh\"><head><meta charset=\"utf-8\"><title>note.md</title>"
        ));
        assert!(html.contains("<div class=\"markdown-body\">"));
        assert!(html.contains("pre code{background:transparent"));
        assert!(html.contains("<h1>标题</h1>"));
        assert!(
            html.contains("<table>") && html.contains("<th>a</th>") && html.contains("<td>1</td>")
        );
        assert!(html.contains("<del>删</del>"));
        assert!(html.contains("type=\"checkbox\""));
        assert!(html.contains("<hr />"));
    }
}
