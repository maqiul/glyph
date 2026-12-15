use std::collections::HashMap;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, ClipboardItem, Context, CursorStyle, ElementId, Entity, FocusHandle, Focusable,
    Font, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, ScrollHandle,
    Styled, StyledText, TextRun, Window, div, prelude::*, px,
};
use gpui_widgets::{
    Button, ImageView, Markdown, Modal, Scrollbar, TextArea, TextInput, ToastItem, ToastStack,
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
const EXPORT_CSS: &str = "body{font-family:-apple-system,\"Segoe UI\",\"Microsoft YaHei\",sans-serif;line-height:1.7;color:#1f2328;max-width:860px;margin:40px auto;padding:0 24px}h1,h2,h3{line-height:1.3;margin:1.5em 0 .5em}h1{font-size:1.9em;border-bottom:1px solid #d0d7de;padding-bottom:.3em}h2{font-size:1.5em}h3{font-size:1.2em}p{margin:.8em 0}code{background:#f6f8fa;padding:2px 6px;border-radius:3px;font-family:Consolas,monospace;font-size:.9em}pre{background:#f6f8fa;padding:16px;border-radius:6px;overflow:auto;border:1px solid #d0d7de}pre code{background:transparent;padding:0}a{color:#0969da}blockquote{margin:1em 0;padding:.5em 1em;border-left:3px solid #0969da;background:#f6f8fa;color:#57606a}table{border-collapse:collapse;width:100%;margin:1em 0}th,td{border:1px solid #d0d7de;padding:8px 12px}th{background:#f6f8fa}img{max-width:100%}hr{border:0;border-top:1px solid #d0d7de;margin:2em 0}.hljs-keyword,.hljs-selector-tag,.hljs-built_in{color:#cf222e}.hljs-string,.hljs-regexp{color:#0a3069}.hljs-comment,.hljs-quote{color:#6e7781;font-style:italic}.hljs-number,.hljs-literal{color:#0550ae}.hljs-title,.hljs-section,.hljs-function{color:#8250df}.hljs-attr,.hljs-attribute,.hljs-variable{color:#116329}.hljs-tag,.hljs-name{color:#116329}.hljs-meta{color:#6e7781}.hljs-type{color:#953800}.hljs-addition{color:#116329;background:#dafbe1}.hljs-deletion{color:#82071e;background:#ffebe9}.task-list-item{list-style:none}.task-list-item input[type=checkbox]{margin-right:6px}.math-block{text-align:center;margin:1em 0;padding:8px 0;font-size:1.1em;overflow-x:auto}.math-inline{font-family:Georgia,'Times New Roman',serif;font-style:italic;padding:0 .15em}.mermaid{display:flex;flex-direction:column;align-items:center;gap:8px;margin:1em 0;padding:12px;background:#f6f8fa;border:1px solid #d0d7de;border-radius:8px;overflow-x:auto}.mermaid .flow-nodes{display:flex;flex-wrap:wrap;gap:6px;justify-content:center}.mermaid .flow-node{padding:3px 10px;border:1px solid #d0d7de;border-radius:6px;background:#fff}.mermaid .flow-edge{font-family:Consolas,monospace;font-size:.9em;color:#57606a}.mermaid pre{margin:0;border:0;background:transparent}@media print{body{max-width:none;margin:0;padding:0}pre,table,blockquote,.math-block,.mermaid{break-inside:avoid}}";

fn printable_html(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"zh\"><head><meta charset=\"utf-8\"><title>{title}</title><style>{EXPORT_CSS}</style></head><body><div class=\"markdown-body\">{body}</div></body></html>"
    )
}

fn preprocess_export_blocks(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed == "$$" {
            let mut end = index + 1;
            while end < lines.len() && lines[end].trim() != "$$" {
                end += 1;
            }
            if end < lines.len() {
                let content = lines[index + 1..end].join("\n");
                out.push_str(&format!(
                    "\n<div class=\"math-block\">{}</div>\n\n",
                    escape_html(&latex_to_display(&content))
                ));
                index = end + 1;
                continue;
            }
        } else if trimmed.len() > 4 && trimmed.starts_with("$$") && trimmed.ends_with("$$") {
            let inner = &trimmed[2..trimmed.len() - 2];
            out.push_str(&format!(
                "\n<div class=\"math-block\">{}</div>\n\n",
                escape_html(&latex_to_display(inner))
            ));
            index += 1;
            continue;
        }
        out.push_str(lines[index]);
        out.push('\n');
        index += 1;
    }
    out
}

fn inline_math_events(text: &str) -> Vec<pulldown_cmark::Event<'static>> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut index = 0;
    while index < text.len() {
        let rest = &text[index..];
        let ch = rest.chars().next().unwrap_or_default();
        if ch == '\\' {
            buf.push(ch);
            index += 1;
            if index < text.len() {
                let next = text[index..].chars().next().unwrap_or_default();
                buf.push(next);
                index += next.len_utf8();
            }
            continue;
        }
        if ch == '$'
            && !rest.starts_with("$$")
            && let Some(rel) = rest[1..].find('$')
            && rel > 0
            && let inner = &rest[1..1 + rel]
            && !inner.contains('\n')
        {
            if !buf.is_empty() {
                out.push(pulldown_cmark::Event::Text(std::mem::take(&mut buf).into()));
            }
            let display = latex_to_display(inner);
            out.push(pulldown_cmark::Event::Html(
                format!(
                    "<span class=\"math-inline\">{}</span>",
                    escape_html(&display)
                )
                .into(),
            ));
            index += rel + 2;
            continue;
        }
        buf.push(ch);
        index += ch.len_utf8();
    }
    if !buf.is_empty() {
        out.push(pulldown_cmark::Event::Text(buf.into()));
    }
    out
}

fn mermaid_html(code: &str) -> String {
    let graph = parse_mermaid(code);
    if graph.nodes.is_empty() && graph.edges.is_empty() {
        return format!(
            "<div class=\"mermaid\"><pre>{}</pre></div>",
            escape_html(code.trim_end())
        );
    }
    let mut out = String::from("<div class=\"mermaid\">");
    if !graph.nodes.is_empty() {
        out.push_str("<div class=\"flow-nodes\">");
        for node in &graph.nodes {
            out.push_str(&format!(
                "<span class=\"flow-node\">{}</span>",
                escape_html(node)
            ));
        }
        out.push_str("</div>");
    }
    for (from, label, to) in &graph.edges {
        out.push_str("<div class=\"flow-edge\">");
        out.push_str(&escape_html(from));
        out.push_str(" ──▶ ");
        if !label.is_empty() {
            out.push_str(&format!("[{}] ", escape_html(label)));
        }
        out.push_str(&escape_html(to));
        out.push_str("</div>");
    }
    out.push_str("</div>");
    out
}

fn code_block_html(lang: &str, code: &str) -> String {
    let lang = lang.trim().to_ascii_lowercase();
    if lang == "mermaid" {
        return mermaid_html(code);
    }
    let code = code.strip_suffix('\n').unwrap_or(code);
    if hl_language(&lang).is_some() {
        let mut out = format!(
            "<pre class=\"hljs\"><code class=\"language-{}\">",
            escape_html(&lang)
        );
        for (line_index, line) in code.split('\n').enumerate() {
            if line_index > 0 {
                out.push('\n');
            }
            out.push_str(&highlight_html(&lang, line));
        }
        out.push_str("</code></pre>");
        out
    } else {
        format!(
            "<pre class=\"hljs\"><code>{}</code></pre>",
            escape_html(code)
        )
    }
}

/// 对齐原版 markdown-it 的常用 GFM 扩展（表格、删除线、任务列表）与 typographer
fn export_body(text: &str) -> String {
    use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_SMART_PUNCTUATION;
    let preprocessed = preprocess_export_blocks(text);
    let mut parser = pulldown_cmark::Parser::new_ext(&preprocessed, options).peekable();
    let mut events: Vec<Event<'static>> = Vec::new();
    while let Some(event) = parser.next() {
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => info
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                let mut code = String::new();
                for inner in parser.by_ref() {
                    match inner {
                        Event::End(TagEnd::CodeBlock) => break,
                        Event::Text(part) => code.push_str(&part),
                        _ => {}
                    }
                }
                events.push(Event::Html(code_block_html(&lang, &code).into()));
            }
            Event::Text(part) => events.extend(inline_math_events(&part)),
            other => events.push(other.into_static()),
        }
    }
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, events.into_iter());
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
    editors: HashMap<PathBuf, Entity<TextArea>>,
    editor_height: gpui::Pixels,
    current: Document,
    cache: HashMap<PathBuf, Document>,
    heading_cache: HashMap<PathBuf, Option<usize>>,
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
    find_open: bool,
    find_query: Entity<TextInput>,
    find_matches: Vec<Range<usize>>,
    find_current: usize,
    find_dirty: bool,
    find_focus_pending: bool,
    toasts: common::TimedToasts,
}

impl MarkdownTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let editor = Self::build_editor(settings.clone(), px(520.), cx);
        let current_path = settings.read(cx).current_path.clone();
        let language = settings.read(cx).language;
        let entity = cx.entity();
        let find_query = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder(tr(language, "markdown.findPlaceholder"))
                .monospace()
                .on_change(move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.find_dirty = true;
                        cx.notify();
                    });
                })
        });
        let watcher = Arc::new(glyph_services::watch::FileWatcher::new());
        let mut this = Self {
            settings,
            editor,
            editors: HashMap::new(),
            editor_height: px(520.),
            current: Document::default(),
            cache: HashMap::new(),
            heading_cache: HashMap::new(),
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
            find_open: false,
            find_query,
            find_matches: Vec::new(),
            find_current: 0,
            find_dirty: false,
            find_focus_pending: false,
            toasts: common::TimedToasts::new(),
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

    fn apply_editor_highlighter(&self, cx: &mut Context<Self>) {
        let highlighter = if self.find_open {
            let query = self.find_query.read(cx).text().to_string();
            if query.is_empty() {
                markdown_highlighter()
            } else {
                find_highlighter(query)
            }
        } else {
            markdown_highlighter()
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_highlighter(Some(highlighter), cx)
        });
    }

    fn attach_editor(
        &mut self,
        path: Option<&Path>,
        text: &str,
        sync_text: bool,
        cx: &mut Context<Self>,
    ) {
        let existing = path.and_then(|path| self.editors.get(path).cloned());
        let editor = match existing {
            Some(editor) => editor,
            None => {
                let editor = Self::build_editor(self.settings.clone(), self.editor_height, cx);
                if let Some(path) = path {
                    self.editors.insert(path.to_path_buf(), editor.clone());
                }
                editor
            }
        };
        if sync_text && editor.read(cx).text() != text {
            editor.update(cx, |editor, cx| {
                editor.set_text_silent(text.to_string(), cx);
            });
        }
        let size = self.settings.read(cx).editor_font_size;
        let height = self.editor_height;
        editor.update(cx, |editor, cx| {
            editor.set_text_size(size, cx);
            editor.set_height(height, cx);
        });
        self.editor = editor;
        self.apply_editor_highlighter(cx);
        self.find_dirty = true;
    }

    fn reset_editor(&mut self, cx: &mut Context<Self>) {
        let editor = Self::build_editor(self.settings.clone(), self.editor_height, cx);
        self.editor = editor;
        self.apply_editor_highlighter(cx);
        self.find_dirty = true;
    }

    fn update_editor_metrics(&self, cx: &mut Context<Self>) {
        let size = self.settings.read(cx).editor_font_size;
        let height = self.editor_height;
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| {
                editor.set_text_size(size, cx);
                editor.set_height(height, cx);
            });
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_text_size(size, cx);
            editor.set_height(height, cx);
        });
    }

    fn adjust_editor_font(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = self.settings.read(cx).editor_font_size + delta;
        self.settings.update(cx, |settings, cx| {
            settings.set_editor_font_size(next);
            cx.notify();
        });
        let size = self.settings.read(cx).editor_font_size;
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| editor.set_text_size(size, cx));
        }
        self.editor
            .update(cx, |editor, cx| editor.set_text_size(size, cx));
        cx.notify();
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
        self.reset_editor(cx);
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
        let language = self.settings.read(cx).language;
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title(tr(language, "markdown.open"))
                        .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "mkdn"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = entity.update(cx, |this, cx| this.open_path(path, cx));
            }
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
                let cached_heading = self.heading_cache.get(&path).copied().flatten();
                self.current = document;
                let text = self.current.text.clone();
                self.attach_editor(Some(&path), &text, true, cx);
                self.active_heading = cached_heading
                    .filter(|index| *index < self.current.headings.len())
                    .or(Some(0));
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
                        let text = this.current.text.clone();
                        this.attach_editor(Some(&path), &text, true, cx);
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
                        this.editors.remove(&path);
                        this.current = Document::default();
                        this.reset_editor(cx);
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
                            let language = this.settings.read(cx).language;
                            this.push_toast(
                                ToastItem::new(tr(language, "common.success")).success(),
                                cx,
                            );
                        }
                        Ok(None) => {}
                        Err(error) => {
                            let language = this.settings.read(cx).language;
                            let message = tr(language, "errors.exportFailed")
                                .replace("{e}", &error.to_string());
                            this.error = Some(message.clone());
                            this.push_toast(ToastItem::new(message).danger(), cx);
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
            if self
                .editors
                .get(&path)
                .is_some_and(|editor| editor.entity_id() == self.editor.entity_id())
            {
                self.reset_editor(cx);
            }
        }
        self.editors.remove(&path);
        self.cache.remove(&path);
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
                            let old_path = this.settings.read(cx).current_path.clone();
                            let dirty = this.current.dirty();
                            if old_path.as_deref() != Some(path.as_path()) {
                                if let Some(old) = old_path {
                                    let same_editor =
                                        this.editors.get(&old).is_some_and(|editor| {
                                            editor.entity_id() == this.editor.entity_id()
                                        });
                                    if same_editor {
                                        this.editors.remove(&old);
                                    }
                                    this.cache.remove(&old);
                                    if let Some(heading) = this.heading_cache.remove(&old) {
                                        this.heading_cache.insert(path.clone(), heading);
                                    }
                                }
                                this.editors.insert(path.clone(), this.editor.clone());
                            }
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
            self.heading_cache.insert(path.clone(), self.active_heading);
            self.cache.insert(path, self.current.clone());
        }
    }

    fn on_text_change(&mut self, text: String, cx: &mut Context<Self>) {
        self.current.text = text;
        self.current.bytes = self.current.text.len();
        self.current.headings = markdown::extract_headings(&self.current.text);
        if self.find_open {
            self.find_dirty = true;
        }
        let dirty = self.current.dirty();
        self.settings.update(cx, |settings, cx| {
            settings.dirty = dirty;
            cx.notify();
        });
        cx.notify();
    }

    fn refresh_find(&mut self, cx: &mut Context<Self>) {
        if !self.find_dirty {
            return;
        }
        self.find_dirty = false;
        if !self.find_open {
            self.find_matches.clear();
            return;
        }
        let query = self.find_query.read(cx).text().to_string();
        self.find_matches = find_matches(&self.current.text, &query);
        if self.find_matches.is_empty() {
            self.find_current = 0;
        } else {
            let caret = self.editor.read(cx).selection().start;
            self.find_current = self
                .find_matches
                .iter()
                .position(|range| range.start >= caret)
                .unwrap_or(0);
        }
        let highlighter = if query.is_empty() {
            markdown_highlighter()
        } else {
            find_highlighter(query)
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_highlighter(Some(highlighter), cx)
        });
    }

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = {
            let editor = self.editor.read(cx);
            let range = editor.selection();
            if range.is_empty() {
                None
            } else {
                Some(editor.text()[range].to_string())
            }
        };
        if let Some(selected) = selected
            && !selected.is_empty()
            && !selected.contains('\n')
        {
            self.find_query
                .update(cx, |input, cx| input.set_text_silent(selected, cx));
        }
        self.find_open = true;
        self.find_dirty = true;
        self.find_focus_pending = true;
        self.sync_editor_height(window.viewport_size().height, cx);
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find_dirty = false;
        self.find_matches.clear();
        self.find_current = 0;
        self.editor.update(cx, |editor, cx| {
            editor.set_highlighter(Some(markdown_highlighter()), cx);
        });
        self.sync_editor_height(window.viewport_size().height, cx);
        let handle = self.editor.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn find_step(&mut self, dir: isize, cx: &mut Context<Self>) {
        self.refresh_find(cx);
        if self.find_matches.is_empty() {
            return;
        }
        let total = self.find_matches.len();
        let current = (self.find_current as isize + dir).rem_euclid(total as isize) as usize;
        self.find_current = current;
        let start = self.find_matches[current].start;
        let line = line_of_offset(&self.current.text, start);
        self.editor.update(cx, |editor, cx| {
            editor.set_caret(start, cx);
            editor.scroll_to_line(line, cx);
        });
        cx.notify();
    }

    fn set_error(&mut self, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        self.push_toast(ToastItem::new(error.to_string()).danger(), cx);
    }

    fn push_toast(&mut self, toast: ToastItem, cx: &mut Context<Self>) {
        common::push_toast(self, cx, toast);
    }

    fn sync_editor_height(&mut self, window_height: gpui::Pixels, cx: &mut Context<Self>) {
        let chrome = if self.settings.read(cx).tabs.is_empty() {
            108.
        } else {
            148.
        } + if self.find_open { 40. } else { 0. };
        let height = px((f32::from(window_height) - chrome).max(120.));
        if (f32::from(height) - f32::from(self.editor_height)).abs() < 1. {
            return;
        }
        self.editor_height = height;
        self.update_editor_metrics(cx);
    }

    fn find_button(
        &self,
        id: &'static str,
        label: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
        handler: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let mut button = div()
            .id(id)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_sm()
            .text_color(theme::text_secondary())
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(style::surface_hover()).text_color(theme::text()))
            .on_click(cx.listener(move |this, _, window, cx| handler(this, window, cx)))
            .child(label);
        if !enabled {
            button = button.opacity(0.4);
        }
        button
    }

    fn render_find_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        let query_empty = self.find_query.read(cx).text().is_empty();
        let total = self.find_matches.len();
        let has_matches = total > 0;
        let count = if query_empty {
            String::new()
        } else if total == 0 {
            tr(language, "markdown.findNoResult")
        } else {
            format!("{} / {}", self.find_current.min(total - 1) + 1, total)
        };
        div()
            .id("md-find-bar")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .flex_shrink_0()
            .px(px(12.))
            .border_b_1()
            .border_color(theme::border())
            .bg(style::surface())
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let keystroke = &event.keystroke;
                let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
                let shift = keystroke.modifiers.shift;
                let key = keystroke.key.as_str();
                if ctrl && !shift && key == "f" {
                    this.open_find(window, cx);
                    cx.stop_propagation();
                } else if key == "enter" && !ctrl {
                    this.find_step(if shift { -1 } else { 1 }, cx);
                    cx.stop_propagation();
                } else if key == "escape" {
                    this.close_find(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .max_w(px(360.))
                    .child(self.find_query.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .min_w(px(56.))
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(count),
            )
            .child(
                self.find_button("md-find-prev", "↑", has_matches, cx, |this, _, cx| {
                    this.find_step(-1, cx)
                }),
            )
            .child(
                self.find_button("md-find-next", "↓", has_matches, cx, |this, _, cx| {
                    this.find_step(1, cx)
                }),
            )
            .child(
                self.find_button("md-find-close", "✕", true, cx, |this, window, cx| {
                    this.close_find(window, cx)
                }),
            )
            .into_any_element()
    }

    fn render_editor_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut pane = div()
            .id("markdown-editor")
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden();
        if self.find_open {
            pane = pane.child(self.render_find_bar(cx));
        }
        pane.child(
            div()
                .flex_1()
                .min_h(px(0.))
                .min_w_0()
                .overflow_hidden()
                .child(self.editor.clone()),
        )
        .into_any_element()
    }

    fn render_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let max_width = common::max_content_width(self.settings.read(cx).line_width);
        let sections = split_preview_sections(&self.current.text);
        let editor_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let mode = self.settings.read(cx).mode;
        // 大纲跟随滚动位置高亮：max_offset 为 0 说明预览尚未布局或内容未溢出
        let top = self.scroll.top_item();
        let max_offset = self.scroll.max_offset().y;
        if self.pending_jump == Some(top) {
            self.pending_jump = None;
        } else if self.pending_jump.is_none()
            && (mode == EditorMode::Preview || !editor_focused)
            && mode != EditorMode::Edit
            && max_offset > px(0.)
        {
            // 滚轮可能把 offset 推过 max_offset，按夹紧后的视口顶部定位所在小节
            let offset_y = self.scroll.offset().y.clamp(-max_offset, px(0.));
            let viewport_top = self.scroll.bounds().top() - offset_y;
            let mut heading = None;
            for (index, section) in sections
                .iter()
                .enumerate()
                .take(self.scroll.children_count())
            {
                let Some(bounds) = self.scroll.bounds_for_item(index) else {
                    continue;
                };
                if bounds.top() <= viewport_top + px(1.)
                    && let Some(section_heading) = section.heading
                {
                    heading = Some(section_heading);
                }
            }
            if heading.is_some() {
                self.active_heading = heading;
            }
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
            .on_scroll(cx.listener(|this, _, _, cx| {
                this.pending_jump = None;
                cx.notify();
            }));
        for (section_index, section) in sections.iter().enumerate() {
            container = container.child(self.render_markdown_section(
                section,
                max_width,
                section_index,
                window,
                cx,
            ));
        }
        container.into_any_element()
    }

    fn update_heading_from_caret(&mut self, cx: &Context<Self>) {
        if self.pending_jump.is_some() {
            return;
        }
        let lines = heading_lines(&self.current.text);
        if lines.is_empty() {
            self.active_heading = None;
            return;
        }
        let cursor_line = self.editor.read(cx).caret().0;
        let mut active = Some(0);
        for (index, line) in lines.iter().enumerate() {
            if cursor_line >= *line {
                active = Some(index);
            }
        }
        self.active_heading = active;
    }

    fn flush_prose(
        &self,
        lines: &mut Vec<String>,
        container: gpui::Div,
        base_dir: Option<&Path>,
        cx: &Context<Self>,
    ) -> gpui::Div {
        if lines.is_empty() {
            return container;
        }
        let raw = lines.join("\n");
        lines.clear();
        let language = self.settings.read(cx).language;
        let font_size = self.settings.read(cx).font_size.pixels();
        let text = preprocess_prose(&raw, base_dir, language);
        container.child(self.markdown_segment(text, language, font_size, cx))
    }

    fn render_markdown_section(
        &mut self,
        section: &PreviewSection,
        max_width: gpui::Pixels,
        section_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let language = self.settings.read(cx).language;
        let font_size = self.settings.read(cx).font_size.pixels();
        let base_dir = self
            .settings
            .read(cx)
            .current_path
            .as_ref()
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let mut container = div()
            .w_full()
            .max_w(max_width)
            .flex()
            .flex_col()
            .gap(px(16.));
        let mut paragraph: Vec<String> = Vec::new();
        let mut block_index = 0usize;
        let mut index = 0usize;
        while index < section.lines.len() {
            let line = &section.lines[index];
            if let Some((marker, count, info)) = parse_fence_open(line) {
                container = self.flush_prose(&mut paragraph, container, base_dir.as_deref(), cx);
                let mut code_lines = Vec::new();
                index += 1;
                while index < section.lines.len() {
                    if is_fence_close(&section.lines[index], marker, count) {
                        index += 1;
                        break;
                    }
                    code_lines.push(section.lines[index].clone());
                    index += 1;
                }
                let code = code_lines.join("\n");
                let lang = info
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let block = if lang == "mermaid" {
                    render_mermaid_card(&code)
                } else {
                    self.render_code_card(
                        &lang,
                        &code,
                        section_index * 1000 + block_index,
                        window,
                        cx,
                    )
                };
                container = container.child(block);
                block_index += 1;
                continue;
            }
            let trimmed = line.trim();
            if trimmed == "$$" {
                container = self.flush_prose(&mut paragraph, container, base_dir.as_deref(), cx);
                let mut math_lines = Vec::new();
                index += 1;
                while index < section.lines.len() && section.lines[index].trim() != "$$" {
                    math_lines.push(section.lines[index].clone());
                    index += 1;
                }
                if index < section.lines.len() && section.lines[index].trim() == "$$" {
                    index += 1;
                }
                let display = latex_to_display(&math_lines.join("\n"));
                container = container.child(render_math_block(&display, font_size));
                block_index += 1;
                continue;
            }
            if trimmed.len() > 4 && trimmed.starts_with("$$") && trimmed.ends_with("$$") {
                container = self.flush_prose(&mut paragraph, container, base_dir.as_deref(), cx);
                let display = latex_to_display(&trimmed[2..trimmed.len() - 2]);
                container = container.child(render_math_block(&display, font_size));
                block_index += 1;
                index += 1;
                continue;
            }
            if let Some((alt, source, title)) = parse_image_line(line) {
                container = self.flush_prose(&mut paragraph, container, base_dir.as_deref(), cx);
                container = container.child(self.render_image_block(
                    &alt,
                    &source,
                    &title,
                    base_dir.as_deref(),
                    &language,
                    max_width,
                ));
                block_index += 1;
                index += 1;
                continue;
            }
            paragraph.push(line.clone());
            index += 1;
        }
        self.flush_prose(&mut paragraph, container, base_dir.as_deref(), cx)
            .into_any_element()
    }

    fn render_code_card(
        &self,
        lang: &str,
        code: &str,
        block_key: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let language = self.settings.read(cx).language;
        let display_lang = if lang.is_empty() {
            "text".to_string()
        } else {
            lang.to_string()
        };
        let copy_code = code.to_string();
        let handle = window
            .use_keyed_state(
                ElementId::Name(format!("md-code-scroll-{block_key}").into()),
                cx,
                |_, _| ScrollHandle::new(),
            )
            .read(cx)
            .clone();
        let mono = gpui::font(style::MONO);
        let code = code.strip_suffix('\n').unwrap_or(code);
        let lines: Vec<&str> = if code.is_empty() {
            vec![""]
        } else {
            code.split('\n').collect()
        };
        let mut body = div()
            .id(format!("md-code-body-{block_key}"))
            .w_full()
            .min_w(px(0.))
            .overflow_x_scroll()
            .track_scroll(&handle)
            .px(px(14.))
            .py(px(12.))
            .font_family(style::MONO)
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(theme::text());
        for line in lines {
            let shown = if line.is_empty() { " " } else { line };
            let runs = highlight_runs(&display_lang, shown, &mono);
            body = body.child(
                div()
                    .whitespace_nowrap()
                    .child(StyledText::new(shown.to_string()).with_runs(runs)),
            );
        }
        div()
            .w_full()
            .min_w(px(0.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::border())
            .bg(style::surface())
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(display_lang)
                    .child(
                        div()
                            .id(format!("md-code-copy-{block_key}"))
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .text_xs()
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| {
                                style.bg(style::surface_hover()).text_color(theme::text())
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy_code.clone()));
                                let language = this.settings.read(cx).language;
                                let toast = ToastItem::new(tr(language, "common.copied")).success();
                                this.push_toast(toast, cx);
                            }))
                            .child(tr(language, "common.copy")),
                    ),
            )
            .child(body)
            .child(div().px(px(8.)).pb(px(4.)).child(Scrollbar::horizontal(
                ElementId::Name(format!("md-code-sb-{block_key}").into()),
                handle,
            )))
            .into_any_element()
    }

    fn render_image_block(
        &self,
        alt: &str,
        source: &str,
        title: &str,
        base_dir: Option<&Path>,
        language: &Language,
        max_width: gpui::Pixels,
    ) -> AnyElement {
        let mut block = div().w_full().flex().flex_col().items_center().gap(px(8.));
        match resolve_image_source(source, base_dir) {
            ImageResolved::Remote(url) => {
                block = block.child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .child(ImageView::new(url).fit_contain().w(px(640.)).h(px(360.))),
                );
            }
            ImageResolved::Local(path) => match check_image_file(&path) {
                Ok(_) => {
                    let max_w = f32::from(max_width).max(160.);
                    let max_h = 480.;
                    let (dw, dh) = image_display_size(&path, max_w, max_h);
                    block =
                        block.child(
                            div().w_full().flex().justify_center().child(
                                ImageView::from_file(path).fit_contain().w(px(dw)).h(px(dh)),
                            ),
                        );
                }
                Err(ImageIssue::TooLarge(bytes)) => {
                    let message = tr(*language, "markdown.imageTooLarge")
                        .replace("{bytes}", &bytes.to_string());
                    block = block.child(image_placeholder(&message, theme::warning()));
                }
                Err(ImageIssue::Missing) => {
                    let name = image_display_name(alt, source);
                    let message = tr(*language, "markdown.imageMissing").replace("{name}", &name);
                    block = block.child(image_placeholder(&message, theme::text_secondary()));
                }
            },
        }
        let caption = match (alt.trim(), title.trim()) {
            ("", "") => String::new(),
            ("", title) => title.to_string(),
            (alt, "") => alt.to_string(),
            (alt, title) => format!("{alt} · {title}"),
        };
        if !caption.is_empty() {
            block = block.child(
                div()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(caption),
            );
        }
        block.into_any_element()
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

    fn markdown_segment(
        &self,
        text: String,
        language: Language,
        font_size: f32,
        _cx: &Context<Self>,
    ) -> AnyElement {
        Markdown::new(text)
            .text_size(font_size)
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
            Ok(()) => {
                let toast = ToastItem::new(tr(language, "markdown.printHint")).success();
                self.push_toast(toast, cx);
            }
            Err(error) => {
                let message =
                    tr(language, "errors.exportFailed").replace("{e}", &error.to_string());
                self.error = Some(message.clone());
                self.push_toast(ToastItem::new(message).danger(), cx);
            }
        }
        self.show_export = false;
        cx.notify();
    }

    /// 原版 `handleKeydown`（MarkdownTool.vue 228-255）。
    fn handle_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        } else if key == "escape" && self.find_open {
            self.close_find(window, cx);
        } else if key == "escape" && self.settings.read(cx).immersive {
            self.settings.update(cx, |settings, cx| {
                settings.immersive = false;
                cx.notify();
            });
        } else if ctrl && !shift && key == "f" {
            self.open_find(window, cx);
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
                    this.adjust_editor_font(delta, cx);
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
                        cx.listener(move |this, _, window, cx| {
                            this.active_heading = Some(index);
                            let (child, line) = this.locate_heading(index);
                            let mode = this.settings.read(cx).mode;
                            if mode != EditorMode::Preview {
                                let line0 = line.saturating_sub(1);
                                let offset = line_start_offset(&this.current.text, line0);
                                this.editor.update(cx, |editor, cx| {
                                    editor.set_caret(offset, cx);
                                    editor.scroll_to_line(line0, cx);
                                });
                                let handle = this.editor.read(cx).focus_handle(cx);
                                window.focus(&handle, cx);
                            }
                            if mode != EditorMode::Edit {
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

fn parse_fence_open(line: &str) -> Option<(char, usize, String)> {
    let trimmed = line.trim_start();
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|c| *c == marker).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    let info = rest.trim();
    if marker == '`' && info.contains('`') {
        return None;
    }
    Some((marker, count, info.to_string()))
}

fn is_fence_close(line: &str, marker: char, count: usize) -> bool {
    let trimmed = line.trim_start();
    let run = trimmed.chars().take_while(|c| *c == marker).count();
    run >= count && trimmed.chars().skip(run).all(|c| c.is_whitespace())
}

fn split_preview_sections(text: &str) -> Vec<PreviewSection> {
    let mut sections: Vec<PreviewSection> = Vec::new();
    let mut headings = 0usize;
    let mut fence: Option<(char, usize)> = None;
    for (line_index, line) in text.lines().enumerate() {
        let is_heading;
        if let Some((marker, count)) = fence {
            is_heading = false;
            if is_fence_close(line, marker, count) {
                fence = None;
            }
        } else if let Some((marker, count, _)) = parse_fence_open(line) {
            is_heading = false;
            fence = Some((marker, count));
        } else {
            is_heading = heading_level(line).is_some();
        }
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
        }
        if let Some(section) = sections.last_mut() {
            section.lines.push(line.to_string());
        }
    }
    // 空白前言会与大纲下标错位，直接丢弃
    sections.retain(|section| section.lines.iter().any(|line| !line.trim().is_empty()));
    sections
}

fn heading_lines(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for (line_index, line) in text.lines().enumerate() {
        if let Some((marker, count)) = fence {
            if is_fence_close(line, marker, count) {
                fence = None;
            }
            continue;
        }
        if let Some((marker, count, _)) = parse_fence_open(line) {
            fence = Some((marker, count));
            continue;
        }
        if heading_level(line).is_some() {
            out.push(line_index + 1);
        }
    }
    out
}

fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn line_of_offset(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
}

fn line_start_offset(text: &str, line0: usize) -> usize {
    if line0 == 0 {
        return 0;
    }
    let mut seen = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            seen += 1;
            if seen == line0 {
                return index + 1;
            }
        }
    }
    text.len()
}

fn find_matches(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let lower_text = text.to_lowercase();
    let lower_query = query.to_lowercase();
    let mut out = Vec::new();
    if !lower_query.is_empty() && lower_text.len() == text.len() {
        let mut start = 0usize;
        while start < lower_text.len() {
            let Some(pos) = lower_text[start..].find(&lower_query) else {
                break;
            };
            let match_start = start + pos;
            let match_end = match_start + lower_query.len();
            if text.is_char_boundary(match_start) && text.is_char_boundary(match_end) {
                out.push(match_start..match_end);
            }
            start = match_end.max(match_start + 1);
            while start < lower_text.len() && !lower_text.is_char_boundary(start) {
                start += 1;
            }
        }
    } else {
        for (index, _) in text.match_indices(query) {
            out.push(index..index + query.len());
        }
    }
    out
}

fn parse_image_line(line: &str) -> Option<(String, String, String)> {
    let trimmed = line.trim();
    let (alt, source, title, consumed) = parse_inline_image_at(trimmed)?;
    if consumed != trimmed.len() {
        return None;
    }
    Some((alt, source, title))
}

fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn read_latex_group_after_open(chars: &[char], index: &mut usize) -> String {
    let mut depth = 1usize;
    let mut out = String::new();
    while *index < chars.len() {
        let ch = chars[*index];
        *index += 1;
        if ch == '{' {
            depth += 1;
            out.push(ch);
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                break;
            }
            out.push(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

fn read_latex_arg(chars: &[char], index: &mut usize) -> String {
    while *index < chars.len() && chars[*index].is_whitespace() {
        *index += 1;
    }
    if *index >= chars.len() {
        return String::new();
    }
    if chars[*index] == '{' {
        *index += 1;
        return read_latex_group_after_open(chars, index);
    }
    if chars[*index] == '\\' {
        let mut out = String::new();
        out.push(chars[*index]);
        *index += 1;
        while *index < chars.len() && chars[*index].is_ascii_alphabetic() {
            out.push(chars[*index]);
            *index += 1;
        }
        return out;
    }
    let ch = chars[*index];
    *index += 1;
    ch.to_string()
}

fn latex_to_display(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let output = convert_latex(&chars, &mut index);
    normalize_math_spaces(&output)
}

fn convert_chars(chars: &[char]) -> String {
    let mut index = 0usize;
    convert_latex(chars, &mut index)
}

fn convert_latex_str(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    convert_chars(&chars)
}

fn convert_latex(chars: &[char], index: &mut usize) -> String {
    let mut out = String::new();
    while *index < chars.len() {
        let ch = chars[*index];
        *index += 1;
        match ch {
            '\\' => {
                if *index >= chars.len() {
                    continue;
                }
                let next = chars[*index];
                if !next.is_ascii_alphabetic() {
                    *index += 1;
                    match next {
                        '\\' => out.push('\n'),
                        ',' | ';' | ':' | '!' | ' ' => out.push(' '),
                        '{' | '}' | '%' | '$' | '&' | '#' | '_' => out.push(next),
                        _ => {}
                    }
                    continue;
                }
                let mut name = String::new();
                while *index < chars.len() && chars[*index].is_ascii_alphabetic() {
                    name.push(chars[*index]);
                    *index += 1;
                }
                match name.as_str() {
                    "frac" | "dfrac" | "tfrac" => {
                        let num = convert_latex_str(&read_latex_arg(chars, index));
                        let den = convert_latex_str(&read_latex_arg(chars, index));
                        if num.chars().count() <= 1 && den.chars().count() <= 1 {
                            out.push_str(&format!("{num}/{den}"));
                        } else {
                            out.push_str(&format!("({num})/({den})"));
                        }
                    }
                    "sqrt" => {
                        while *index < chars.len() && chars[*index].is_whitespace() {
                            *index += 1;
                        }
                        let mut degree = String::new();
                        if *index < chars.len() && chars[*index] == '[' {
                            *index += 1;
                            let mut raw = String::new();
                            while *index < chars.len() && chars[*index] != ']' {
                                raw.push(chars[*index]);
                                *index += 1;
                            }
                            if *index < chars.len() {
                                *index += 1;
                            }
                            degree = convert_latex_str(&raw);
                        }
                        let content = convert_latex_str(&read_latex_arg(chars, index));
                        if degree.is_empty() {
                            if content.chars().count() <= 1 {
                                out.push_str(&format!("√{content}"));
                            } else {
                                out.push_str(&format!("√({content})"));
                            }
                        } else if degree.chars().count() <= 1 {
                            out.push_str(&format!("{}√({content})", superscript_text(&degree)));
                        } else {
                            out.push_str(&format!("^({degree})√({content})"));
                        }
                    }
                    "text" | "textrm" | "mathrm" | "mathbf" | "mathit" | "mathsf" | "mathtt"
                    | "operatorname" | "mbox" => {
                        let raw = read_latex_arg(chars, index);
                        out.push_str(raw.trim());
                    }
                    "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "displaystyle"
                    | "textstyle" | "scriptstyle" | "limits" | "nolimits" => {}
                    "begin" | "end" => {
                        let _ = read_latex_arg(chars, index);
                    }
                    "quad" => out.push_str("  "),
                    "qquad" => out.push_str("    "),
                    _ => {
                        if let Some(symbol) = latex_symbol(&name) {
                            out.push_str(symbol);
                        } else if let Some(function) = latex_function(&name) {
                            out.push_str(function);
                        } else {
                            out.push_str(&name);
                        }
                    }
                }
            }
            '{' => {
                let inner = read_latex_group_after_open(chars, index);
                out.push_str(&convert_latex_str(&inner));
            }
            '}' => {}
            '^' => {
                let raw = read_latex_arg(chars, index);
                let inner = convert_latex_str(&raw);
                out.push_str(&superscript_text(&inner));
            }
            '_' => {
                let raw = read_latex_arg(chars, index);
                let inner = convert_latex_str(&raw);
                out.push_str(&subscript_text(&inner));
            }
            '&' | '~' => out.push(' '),
            _ => out.push(ch),
        }
    }
    out
}

fn latex_symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ε",
        "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "vartheta" => "ϑ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "omicron" => "ο",
        "pi" => "π",
        "varpi" => "ϖ",
        "rho" => "ρ",
        "sigma" => "σ",
        "varsigma" => "ς",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "φ",
        "varphi" => "ϕ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "cdot" => "·",
        "times" => "×",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "le" | "leq" => "≤",
        "ge" | "geq" => "≥",
        "ne" | "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "simeq" => "≃",
        "propto" => "∝",
        "infty" => "∞",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "prod" => "∏",
        "int" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "to" | "rightarrow" => "→",
        "leftarrow" => "←",
        "Rightarrow" => "⇒",
        "Leftarrow" => "⇐",
        "leftrightarrow" => "↔",
        "Leftrightarrow" => "⇔",
        "mapsto" => "↦",
        "gets" => "←",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "land" => "∧",
        "lor" => "∨",
        "neg" | "lnot" => "¬",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "perp" => "⊥",
        "parallel" => "∥",
        "angle" => "∠",
        "degree" | "deg" => "°",
        "circ" => "°",
        "dots" | "ldots" | "dotsb" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "prime" => "′",
        "hbar" => "ℏ",
        "ell" => "ℓ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "aleph" => "ℵ",
        "therefore" => "∴",
        "because" => "∵",
        _ => return None,
    })
}

fn latex_function(name: &str) -> Option<&'static str> {
    Some(match name {
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "cot" => "cot",
        "sec" => "sec",
        "csc" => "csc",
        "arcsin" => "arcsin",
        "arccos" => "arccos",
        "arctan" => "arctan",
        "sinh" => "sinh",
        "cosh" => "cosh",
        "tanh" => "tanh",
        "log" => "log",
        "ln" => "ln",
        "lg" => "lg",
        "exp" => "exp",
        "lim" => "lim",
        "max" => "max",
        "min" => "min",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "dim" => "dim",
        "ker" => "ker",
        "gcd" => "gcd",
        "arg" => "arg",
        "Pr" => "Pr",
        "mod" => "mod",
        "bmod" => "mod",
        _ => return None,
    })
}

fn sup_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '⁰',
        '1' => '¹',
        '2' => '²',
        '3' => '³',
        '4' => '⁴',
        '5' => '⁵',
        '6' => '⁶',
        '7' => '⁷',
        '8' => '⁸',
        '9' => '⁹',
        '+' => '⁺',
        '-' => '⁻',
        '=' => '⁼',
        '(' => '⁽',
        ')' => '⁾',
        'a' => 'ᵃ',
        'b' => 'ᵇ',
        'c' => 'ᶜ',
        'd' => 'ᵈ',
        'e' => 'ᵉ',
        'f' => 'ᶠ',
        'g' => 'ᵍ',
        'h' => 'ʰ',
        'i' => 'ⁱ',
        'j' => 'ʲ',
        'k' => 'ᵏ',
        'l' => 'ˡ',
        'm' => 'ᵐ',
        'n' => 'ⁿ',
        'o' => 'ᵒ',
        'p' => 'ᵖ',
        'r' => 'ʳ',
        's' => 'ˢ',
        't' => 'ᵗ',
        'u' => 'ᵘ',
        'v' => 'ᵛ',
        'w' => 'ʷ',
        'x' => 'ˣ',
        'y' => 'ʸ',
        'z' => 'ᶻ',
        'A' => 'ᴬ',
        'B' => 'ᴮ',
        'D' => 'ᴰ',
        'E' => 'ᴱ',
        'G' => 'ᴳ',
        'H' => 'ᴴ',
        'I' => 'ᴵ',
        'J' => 'ᴶ',
        'K' => 'ᴷ',
        'L' => 'ᴸ',
        'M' => 'ᴹ',
        'N' => 'ᴺ',
        'O' => 'ᴼ',
        'P' => 'ᴾ',
        'R' => 'ᴿ',
        'T' => 'ᵀ',
        'U' => 'ᵁ',
        'V' => 'ⱽ',
        'W' => 'ᵂ',
        '°' => '°',
        '′' => '′',
        '*' => '*',
        ' ' => ' ',
        _ => return None,
    })
}

fn superscript_text(input: &str) -> String {
    input
        .chars()
        .map(sup_char)
        .collect::<Option<String>>()
        .unwrap_or_else(|| format!("^({input})"))
}

fn sub_char(ch: char) -> Option<char> {
    Some(match ch {
        '0' => '₀',
        '1' => '₁',
        '2' => '₂',
        '3' => '₃',
        '4' => '₄',
        '5' => '₅',
        '6' => '₆',
        '7' => '₇',
        '8' => '₈',
        '9' => '₉',
        '+' => '₊',
        '-' => '₋',
        '=' => '₌',
        '(' => '₍',
        ')' => '₎',
        'a' => 'ₐ',
        'e' => 'ₑ',
        'h' => 'ₕ',
        'i' => 'ᵢ',
        'j' => 'ⱼ',
        'k' => 'ₖ',
        'l' => 'ₗ',
        'm' => 'ₘ',
        'n' => 'ₙ',
        'o' => 'ₒ',
        'p' => 'ₚ',
        'r' => 'ᵣ',
        's' => 'ₛ',
        't' => 'ₜ',
        'u' => 'ᵤ',
        'v' => 'ᵥ',
        'x' => 'ₓ',
        _ => return None,
    })
}

fn subscript_text(input: &str) -> String {
    input
        .chars()
        .map(sub_char)
        .collect::<Option<String>>()
        .unwrap_or_else(|| format!("_({input})"))
}

fn normalize_math_spaces(input: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for ch in input.chars() {
        if ch == '\n' {
            while out.ends_with(' ') {
                out.pop();
            }
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            last_space = true;
        } else if ch.is_whitespace() {
            if !last_space && !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out.trim().to_string()
}

#[derive(Default)]
struct MermaidGraph {
    nodes: Vec<String>,
    edges: Vec<(String, String, String)>,
}

impl MermaidGraph {
    fn push_node(&mut self, label: &str) {
        if !label.is_empty() && !self.nodes.iter().any(|node| node == label) {
            self.nodes.push(label.to_string());
        }
    }
}

fn clean_mermaid_label(raw: &str) -> String {
    let mut text = raw.trim().trim_matches(';').trim();
    if text.len() >= 2 {
        let first = text.chars().next().unwrap();
        let last = text.chars().last().unwrap();
        if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
            let start = first.len_utf8();
            let end = text.len() - last.len_utf8();
            if start <= end {
                text = &text[start..end];
            }
        }
    }
    text.trim()
        .replace("<br/>", " ")
        .replace("<br>", " ")
        .trim()
        .to_string()
}

fn parse_mermaid_node(raw: &str) -> (String, String) {
    let raw = raw.trim().trim_matches(';').trim();
    let raw = raw.split(":::").next().unwrap_or(raw).trim();
    let bracket_pos = raw
        .char_indices()
        .find(|(_, c)| matches!(c, '[' | '(' | '{' | '>'))
        .map(|(index, _)| index);
    let label_part = match bracket_pos {
        Some(pos) => raw[pos..].trim().to_string(),
        None => String::new(),
    };
    let id = match bracket_pos {
        Some(pos) => raw[..pos].trim().to_string(),
        None => raw.to_string(),
    };
    let mut label_source = label_part.as_str();
    if !label_source.is_empty() {
        let is_open = |c: char| matches!(c, '[' | '(' | '{' | '>');
        let is_close = |c: char| matches!(c, ']' | ')' | '}' | '>');
        label_source = label_source.trim_start_matches(is_open);
        label_source = label_source.trim_end_matches(is_close);
        label_source = label_source.trim();
        if label_source.len() >= 2 {
            let first = label_source.chars().next().unwrap();
            let last = label_source.chars().last().unwrap();
            if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
                let start = first.len_utf8();
                let end = label_source.len() - last.len_utf8();
                if start <= end {
                    label_source = &label_source[start..end];
                }
            }
        }
    }
    let id_clean = clean_mermaid_label(&id);
    let label = if label_source.is_empty() {
        id_clean.clone()
    } else {
        clean_mermaid_label(label_source)
    };
    (id_clean, label)
}

fn find_mermaid_arrow(line: &str) -> Option<(usize, &'static str)> {
    const ARROWS: &[&str] = &[
        "-->>", "->>", "-.->", "==>", "-->", "--x", "--o", "---", "->", "=>", "==", "-.-", "--",
    ];
    let mut index = 0usize;
    while index < line.len() {
        for arrow in ARROWS {
            if line[index..].starts_with(arrow) {
                return Some((index, arrow));
            }
        }
        index += line[index..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
    }
    None
}

fn find_colon_outside_brackets(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut index = 0usize;
    while index < text.len() {
        let ch = text[index..].chars().next().unwrap();
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            index += ch.len_utf8();
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ':' if depth <= 0 && !text[index + 1..].starts_with("//") => {
                return Some(index);
            }
            _ => {}
        }
        index += ch.len_utf8();
    }
    None
}

fn resolve_mermaid_label(raw: &str, labels: &mut HashMap<String, String>) -> String {
    let (id, label) = parse_mermaid_node(raw);
    if !label.is_empty() && label != id {
        labels.insert(id, label.clone());
        label
    } else {
        labels.get(&id).cloned().unwrap_or(label)
    }
}

fn parse_mermaid(code: &str) -> MermaidGraph {
    let mut graph = MermaidGraph::default();
    let mut labels: HashMap<String, String> = HashMap::new();
    for raw_line in code.lines() {
        let line = raw_line.trim().trim_end_matches(';').trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("flowchart")
            || lower == "graph"
            || lower.starts_with("graph ")
            || lower.starts_with("direction ")
            || lower.starts_with("subgraph")
            || lower == "end"
            || lower.starts_with("classdef")
            || lower.starts_with("class ")
            || lower.starts_with("style ")
            || lower.starts_with("linkstyle")
            || lower.starts_with("click ")
            || lower.starts_with("sequencediagram")
            || lower.starts_with("pie")
            || lower.starts_with("gantt")
            || lower.starts_with("statediagram")
        {
            continue;
        }
        if let Some((pos, arrow)) = find_mermaid_arrow(line) {
            let left = line[..pos].trim();
            let mut right = line[pos + arrow.len()..].trim();
            let mut label = String::new();
            if let Some(pipe) = right.strip_prefix('|')
                && let Some(close) = pipe.find('|')
            {
                label = clean_mermaid_label(&pipe[..close]);
                right = pipe[close + 1..].trim();
            }
            if label.is_empty()
                && let Some(colon) = find_colon_outside_brackets(right)
            {
                label = clean_mermaid_label(&right[colon + 1..]);
                right = right[..colon].trim();
            }
            let from = resolve_mermaid_label(left, &mut labels);
            let to = resolve_mermaid_label(right, &mut labels);
            if !from.is_empty() && !to.is_empty() {
                graph.push_node(&from);
                graph.push_node(&to);
                graph.edges.push((from, label, to));
            }
            continue;
        }
        let standalone = line.trim_start_matches('-').trim();
        if standalone
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
            && (standalone.contains('[') || standalone.contains('(') || standalone.contains('{'))
        {
            let label = resolve_mermaid_label(standalone, &mut labels);
            graph.push_node(&label);
        }
    }
    graph
}

fn render_mermaid_card(code: &str) -> AnyElement {
    let graph = parse_mermaid(code);
    let mut card = div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::border())
        .bg(style::surface());
    if graph.nodes.is_empty() && graph.edges.is_empty() {
        return card
            .child(
                div()
                    .w_full()
                    .font_family(style::MONO)
                    .text_size(px(13.))
                    .text_color(theme::text_secondary())
                    .child(code.trim_end().to_string()),
            )
            .into_any_element();
    }
    if !graph.nodes.is_empty() {
        let mut row = div().flex().flex_wrap().justify_center().gap(px(6.));
        for node in &graph.nodes {
            row = row.child(
                div()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::bg())
                    .text_sm()
                    .text_color(theme::text())
                    .child(node.clone()),
            );
        }
        card = card.child(row);
    }
    if !graph.edges.is_empty() {
        let mut edges = div().flex().flex_col().items_center().gap(px(4.));
        for (from, label, to) in &graph.edges {
            let text = if label.is_empty() {
                format!("{from} ──▶ {to}")
            } else {
                format!("{from} ──▶ [{label}] {to}")
            };
            edges = edges.child(
                div()
                    .font_family(style::MONO)
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(text),
            );
        }
        card = card.child(edges);
    }
    card.into_any_element()
}

fn render_math_block(display: &str, font_size: f32) -> AnyElement {
    div()
        .w_full()
        .flex()
        .justify_center()
        .py(px(8.))
        .child(
            div()
                .px(px(14.))
                .py(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::border())
                .bg(style::surface())
                .text_size(px(font_size * 1.12))
                .line_height(px(font_size * 1.7))
                .text_color(theme::text())
                .whitespace_normal()
                .child(display.to_string()),
        )
        .into_any_element()
}

const MAX_IMAGE_BYTES: u64 = 25 * 1024 * 1024;

enum ImageResolved {
    Remote(String),
    Local(PathBuf),
}

enum ImageIssue {
    Missing,
    TooLarge(u64),
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_image_source(raw: &str, base_dir: Option<&Path>) -> ImageResolved {
    let source = raw.trim().trim_matches(|c| c == '<' || c == '>').trim();
    let lower = source.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
    {
        return ImageResolved::Remote(source.to_string());
    }
    let decoded = urlencoding::decode(source)
        .map(|cow| cow.into_owned())
        .unwrap_or_else(|_| source.to_string());
    let mut path_str = decoded.clone();
    if lower.starts_with("file:") {
        let mut rest = &decoded["file:".len()..];
        if let Some(stripped) = rest.strip_prefix("///") {
            rest = stripped;
        } else if let Some(stripped) = rest.strip_prefix("//") {
            if let Some(slash) = stripped.find('/') {
                let host = &stripped[..slash];
                rest = if host.eq_ignore_ascii_case("localhost") {
                    &stripped[slash..]
                } else {
                    stripped
                };
            }
        } else if let Some(stripped) = rest.strip_prefix('/') {
            rest = stripped;
        }
        path_str = rest.to_string();
        if path_str.starts_with('/')
            && path_str.len() > 2
            && path_str.as_bytes().get(2) == Some(&b':')
        {
            path_str = path_str[1..].to_string();
        }
    }
    let bytes = path_str.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let decoded_path = PathBuf::from(&path_str);
    let joined = if decoded_path.is_absolute() || has_drive {
        decoded_path
    } else if let Some(base) = base_dir {
        base.join(decoded_path)
    } else {
        decoded_path
    };
    ImageResolved::Local(normalize_path(&joined))
}

fn image_display_size(path: &Path, max_w: f32, max_h: f32) -> (f32, f32) {
    match image::image_dimensions(path) {
        Ok((width, height)) if width > 0 && height > 0 => {
            let iw = width as f32;
            let ih = height as f32;
            let scale = (max_w / iw).min(max_h / ih).min(1.0);
            ((iw * scale).max(1.0), (ih * scale).max(1.0))
        }
        _ => (max_w.min(320.), 180.),
    }
}

fn check_image_file(path: &Path) -> Result<u64, ImageIssue> {
    let metadata = std::fs::metadata(path).map_err(|_| ImageIssue::Missing)?;
    if !metadata.is_file() {
        return Err(ImageIssue::Missing);
    }
    if metadata.len() > MAX_IMAGE_BYTES {
        return Err(ImageIssue::TooLarge(metadata.len()));
    }
    Ok(metadata.len())
}

fn image_placeholder(message: &str, color: Hsla) -> AnyElement {
    div()
        .min_w(px(200.))
        .max_w(px(480.))
        .min_h(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .px(px(16.))
        .py(px(12.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::border())
        .bg(style::surface())
        .text_sm()
        .text_color(color)
        .text_center()
        .child(message.to_string())
        .into_any_element()
}

fn image_display_name(alt: &str, source: &str) -> String {
    let alt = alt.trim();
    if !alt.is_empty() {
        return alt.to_string();
    }
    let decoded = urlencoding::decode(source.trim())
        .map(|cow| cow.into_owned())
        .unwrap_or_else(|_| source.trim().to_string());
    decoded
        .rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(&decoded)
        .to_string()
}

fn parse_title_part(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let first = text.chars().next().unwrap();
    let close = match first {
        '"' => '"',
        '\'' => '\'',
        '(' => ')',
        _ => return text.trim_matches('"').trim_matches('\'').to_string(),
    };
    if let Some(end) = text[1..].find(close) {
        let after = text[1 + end + 1..].trim();
        if after.is_empty() {
            return text[1..1 + end].to_string();
        }
    }
    text.to_string()
}

fn parse_destination_and_title(inner: &str) -> (String, String) {
    let inner = inner.trim();
    if inner.is_empty() {
        return (String::new(), String::new());
    }
    if let Some(rest) = inner.strip_prefix('<')
        && let Some(close) = rest.find('>')
    {
        let source = rest[..close].to_string();
        let title = parse_title_part(&rest[close + 1..]);
        return (source, title);
    }
    let bytes = inner.as_bytes();
    let mut source_end = inner.len();
    let mut title = String::new();
    let mut index = 0usize;
    while index < inner.len() {
        let ch = inner[index..].chars().next().unwrap();
        if (ch == '"' || ch == '\'' || ch == '(')
            && index > 0
            && bytes[index - 1].is_ascii_whitespace()
        {
            let close = if ch == '(' { ')' } else { ch };
            if let Some(end) = inner[index + 1..].find(close) {
                let after = inner[index + 1 + end + 1..].trim();
                if after.is_empty() {
                    source_end = index;
                    title = inner[index + 1..index + 1 + end].to_string();
                    break;
                }
            }
        }
        index += ch.len_utf8();
    }
    (inner[..source_end].trim().to_string(), title)
}

fn parse_inline_image_at(text: &str) -> Option<(String, String, String, usize)> {
    let rest = text.strip_prefix("![")?;
    let mut depth = 0usize;
    let mut alt_end = None;
    let mut index = 0usize;
    while index < rest.len() {
        let ch = rest[index..].chars().next().unwrap();
        if ch == '\\' {
            index += 1;
            if index < rest.len() {
                index += rest[index..].chars().next().unwrap().len_utf8();
            }
            continue;
        }
        if ch == '[' {
            depth += 1;
        } else if ch == ']' {
            if depth == 0 {
                alt_end = Some(index);
                break;
            }
            depth -= 1;
        }
        index += ch.len_utf8();
    }
    let alt_end = alt_end?;
    let after = rest[alt_end + 1..].strip_prefix('(')?;
    let mut paren_depth = 0usize;
    let mut in_angle = false;
    let mut quote: Option<char> = None;
    let mut end = None;
    let mut scan = 0usize;
    while scan < after.len() {
        let ch = after[scan..].chars().next().unwrap();
        if let Some(active) = quote {
            if ch == '\\' {
                scan += 1;
                if scan < after.len() {
                    scan += after[scan..].chars().next().unwrap().len_utf8();
                }
                continue;
            }
            if ch == active {
                quote = None;
            }
            scan += ch.len_utf8();
            continue;
        }
        match ch {
            '\\' => {
                scan += 1;
                if scan < after.len() {
                    scan += after[scan..].chars().next().unwrap().len_utf8();
                }
                continue;
            }
            '"' | '\''
                if scan == 0
                    || after[..scan]
                        .chars()
                        .last()
                        .is_some_and(|c| c.is_whitespace()) =>
            {
                quote = Some(ch);
            }
            '<' => in_angle = true,
            '>' => in_angle = false,
            '(' if !in_angle => paren_depth += 1,
            ')' if !in_angle => {
                if paren_depth == 0 {
                    end = Some(scan);
                    break;
                }
                paren_depth -= 1;
            }
            _ => {}
        }
        scan += ch.len_utf8();
    }
    let end = end?;
    let (source, title) = parse_destination_and_title(&after[..end]);
    if source.is_empty() {
        return None;
    }
    let alt = rest[..alt_end].to_string();
    let consumed = 2 + alt_end + 1 + 1 + end + 1;
    Some((alt, source, title, consumed))
}

fn format_markdown_destination(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.contains(' ')
        || text.contains('(')
        || text.contains(')')
        || text.contains('<')
        || text.contains('>')
    {
        format!("<{}>", text.replace('>', "%3E"))
    } else {
        text
    }
}

fn find_inline_math_close(rest: &str) -> Option<usize> {
    let mut index = 1usize;
    while index < rest.len() {
        let ch = rest[index..].chars().next().unwrap();
        if ch == '\n' {
            return None;
        }
        if ch == '\\' {
            index += 1;
            if index < rest.len() {
                index += rest[index..].chars().next().unwrap().len_utf8();
            }
            continue;
        }
        if ch == '$' {
            return Some(index);
        }
        index += ch.len_utf8();
    }
    None
}

fn preprocess_prose(text: &str, base_dir: Option<&Path>, language: Language) -> String {
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < text.len() {
        let rest = &text[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '\\' {
            out.push(ch);
            index += ch.len_utf8();
            if index < text.len() {
                let next = text[index..].chars().next().unwrap();
                out.push(next);
                index += next.len_utf8();
            }
            continue;
        }
        if ch == '`' {
            let ticks = rest.chars().take_while(|c| *c == '`').count();
            let delim = "`".repeat(ticks);
            if let Some(close) = rest[ticks..].find(&delim) {
                let end = index + ticks + close + ticks;
                out.push_str(&text[index..end]);
                index = end;
                continue;
            }
        }
        if rest.starts_with("![")
            && let Some((alt, source, title, consumed)) = parse_inline_image_at(rest)
        {
            match resolve_image_source(&source, base_dir) {
                ImageResolved::Remote(_) => out.push_str(&rest[..consumed]),
                ImageResolved::Local(path) => match check_image_file(&path) {
                    Ok(_) => {
                        let destination = format_markdown_destination(&path);
                        out.push_str("![");
                        out.push_str(&alt.replace(']', "\\]"));
                        out.push_str("](");
                        out.push_str(&destination);
                        if !title.trim().is_empty() {
                            out.push_str(&format!(" \"{}\"", title.replace('"', "\\\"")));
                        }
                        out.push(')');
                    }
                    Err(ImageIssue::TooLarge(bytes)) => {
                        let message = tr(language, "markdown.imageTooLarge")
                            .replace("{bytes}", &bytes.to_string());
                        out.push_str(&message);
                    }
                    Err(ImageIssue::Missing) => {
                        let name = image_display_name(&alt, &source);
                        let message =
                            tr(language, "markdown.imageMissing").replace("{name}", &name);
                        out.push_str(&message);
                    }
                },
            }
            index += consumed;
            continue;
        }
        if ch == '$' {
            if rest.starts_with("$$") {
                out.push_str("$$");
                index += 2;
                continue;
            }
            if let Some(close) = find_inline_math_close(rest) {
                let inner = &rest[1..close];
                let starts_ws = inner.chars().next().is_some_and(|c| c.is_whitespace());
                let ends_ws = inner.chars().last().is_some_and(|c| c.is_whitespace());
                if close > 1 && !inner.trim().is_empty() && !starts_ws && !ends_ws {
                    let display = latex_to_display(inner).replace('`', "'");
                    out.push('`');
                    out.push_str(&display);
                    out.push('`');
                    index += close + 1;
                    continue;
                }
            }
        }
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HlKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Title,
    Builtin,
    Meta,
    Attr,
    Tag,
    Added,
    Deleted,
    Literal,
    Type,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HlLang {
    Rust,
    Python,
    Bash,
    Js,
    Java,
    C,
    CSharp,
    Kotlin,
    Swift,
    Go,
    Sql,
    Json,
    Yaml,
    Css,
    Html,
    Markdown,
    Php,
    Ruby,
    Dockerfile,
    Ini,
    Makefile,
    Diff,
}

fn hl_language(lang: &str) -> Option<HlLang> {
    let normalized = lang.trim().to_ascii_lowercase();
    Some(match normalized.as_str() {
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "mts"
        | "cts" => HlLang::Js,
        "java" => HlLang::Java,
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "objc" | "objective-c" => {
            HlLang::C
        }
        "cs" | "csharp" | "c#" => HlLang::CSharp,
        "kt" | "kts" | "kotlin" => HlLang::Kotlin,
        "swift" => HlLang::Swift,
        "go" | "golang" => HlLang::Go,
        "sql" => HlLang::Sql,
        "json" | "jsonc" => HlLang::Json,
        "yaml" | "yml" => HlLang::Yaml,
        "css" | "scss" | "less" => HlLang::Css,
        "html" | "xml" | "vue" | "svg" | "xhtml" => HlLang::Html,
        "markdown" | "md" => HlLang::Markdown,
        "php" => HlLang::Php,
        "ruby" | "rb" => HlLang::Ruby,
        "dockerfile" | "docker" => HlLang::Dockerfile,
        "ini" | "properties" | "toml" | "conf" | "cfg" => HlLang::Ini,
        "makefile" | "make" | "mk" => HlLang::Makefile,
        "diff" | "patch" => HlLang::Diff,
        "rust" | "rs" => HlLang::Rust,
        "python" | "py" => HlLang::Python,
        "bash" | "sh" | "shell" | "zsh" | "console" => HlLang::Bash,
        _ => return None,
    })
}

fn fill_gaps(line: &str, mut tokens: Vec<(Range<usize>, HlKind)>) -> Vec<(Range<usize>, HlKind)> {
    tokens.sort_by_key(|(range, _)| range.start);
    let mut out = Vec::new();
    let mut pos = 0usize;
    for (range, kind) in tokens {
        let start = range.start.max(pos).min(line.len());
        let end = range.end.max(start).min(line.len());
        if start >= end {
            continue;
        }
        if start > pos {
            out.push((pos..start, HlKind::Plain));
        }
        out.push((start..end, kind));
        pos = end;
    }
    if pos < line.len() {
        out.push((pos..line.len(), HlKind::Plain));
    }
    out
}

fn ident_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn ident_continue(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_alphanumeric()
}

fn next_char(line: &str, index: usize) -> Option<char> {
    line.get(index..)?.chars().next()
}

fn block_comment_end(rest: &str, index: usize) -> Option<usize> {
    let after = rest.strip_prefix("/*")?;
    Some(
        after
            .find("*/")
            .map(|offset| index + 2 + offset + 2)
            .unwrap_or(index + rest.len()),
    )
}

fn scan_quoted(line: &str, start: usize, escapes: bool) -> usize {
    let quote = line.as_bytes()[start] as char;
    let mut index = start + 1;
    while index < line.len() {
        let ch = line[index..].chars().next().unwrap();
        index += ch.len_utf8();
        if escapes && ch == '\\' {
            if index < line.len() {
                let next = line[index..].chars().next().unwrap();
                index += next.len_utf8();
            }
            continue;
        }
        if ch == quote {
            break;
        }
    }
    index
}

fn scan_number(line: &str, start: usize) -> usize {
    let bytes = line.as_bytes();
    let mut index = start;
    if bytes.get(index) == Some(&b'0')
        && matches!(
            bytes.get(index + 1),
            Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
        )
    {
        index += 2;
        while index < bytes.len() && (bytes[index].is_ascii_hexdigit() || bytes[index] == b'_') {
            index += 1;
        }
        return index;
    }
    while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'_') {
        index += 1;
    }
    if index < bytes.len()
        && bytes[index] == b'.'
        && bytes
            .get(index + 1)
            .is_some_and(|byte| byte.is_ascii_digit())
    {
        index += 1;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'_') {
            index += 1;
        }
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        let mut probe = index + 1;
        if probe < bytes.len() && matches!(bytes[probe], b'+' | b'-') {
            probe += 1;
        }
        if probe < bytes.len() && bytes[probe].is_ascii_digit() {
            index = probe;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
        }
    }
    while index < bytes.len() && bytes[index].is_ascii_alphanumeric() {
        index += 1;
    }
    index
}

fn is_pascal_case(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase() && chars.any(|c| c.is_lowercase())
}

struct CodeRules {
    keywords: &'static [&'static str],
    builtins: &'static [&'static str],
    literals: &'static [&'static str],
    line_comment: Option<&'static str>,
    block_comment: bool,
    backtick: bool,
    at_keyword: bool,
    macro_bang: bool,
    hash_directive: bool,
    pascal_type: bool,
}

const JS_KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "finally",
    "for",
    "from",
    "function",
    "get",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "namespace",
    "new",
    "of",
    "return",
    "set",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "try",
    "type",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "declare",
    "abstract",
    "readonly",
    "public",
    "private",
    "protected",
    "satisfies",
    "keyof",
    "infer",
    "is",
    "asserts",
    "never",
    "unknown",
    "any",
    "string",
    "number",
    "boolean",
    "symbol",
    "object",
    "bigint",
];
const JS_BUILTINS: &[&str] = &[
    "Array",
    "Boolean",
    "Date",
    "Error",
    "JSON",
    "Map",
    "Math",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "Reflect",
    "RegExp",
    "Set",
    "String",
    "Symbol",
    "WeakMap",
    "WeakSet",
    "console",
    "document",
    "window",
    "fetch",
    "globalThis",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "setTimeout",
    "setInterval",
    "clearTimeout",
    "clearInterval",
    "require",
    "module",
    "exports",
    "process",
];
const JS_LITERALS: &[&str] = &["true", "false", "null", "undefined", "NaN", "Infinity"];

const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "record",
    "permits",
    "return",
    "sealed",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "var",
    "void",
    "volatile",
    "while",
    "yield",
];
const JAVA_BUILTINS: &[&str] = &[
    "System",
    "String",
    "Integer",
    "Long",
    "Double",
    "Float",
    "Boolean",
    "Character",
    "Object",
    "Math",
    "Arrays",
    "Collections",
    "List",
    "Map",
    "Set",
    "ArrayList",
    "HashMap",
    "HashSet",
    "Optional",
    "StringBuilder",
    "Thread",
    "Exception",
    "RuntimeException",
    "Override",
];
const JAVA_LITERALS: &[&str] = &["true", "false", "null"];

const C_KEYWORDS: &[&str] = &[
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "class",
    "namespace",
    "template",
    "typename",
    "public",
    "private",
    "protected",
    "virtual",
    "override",
    "final",
    "friend",
    "operator",
    "new",
    "delete",
    "this",
    "using",
    "try",
    "catch",
    "throw",
    "constexpr",
    "decltype",
    "noexcept",
    "explicit",
    "mutable",
    "concept",
    "requires",
    "co_await",
    "co_return",
    "co_yield",
    "const_cast",
    "dynamic_cast",
    "reinterpret_cast",
    "static_cast",
    "typeid",
    "alignas",
    "alignof",
    "bool",
    "wchar_t",
    "char16_t",
    "char32_t",
    "and",
    "or",
    "not",
    "xor",
];
const C_BUILTINS: &[&str] = &[
    "printf",
    "scanf",
    "malloc",
    "free",
    "calloc",
    "realloc",
    "memcpy",
    "memset",
    "strlen",
    "strcmp",
    "strcpy",
    "std",
    "cout",
    "cin",
    "cerr",
    "endl",
    "vector",
    "string",
    "map",
    "set",
    "unordered_map",
    "unique_ptr",
    "shared_ptr",
    "make_unique",
    "make_shared",
    "size_t",
    "int32_t",
    "uint32_t",
    "int64_t",
    "uint64_t",
    "uint8_t",
];
const C_LITERALS: &[&str] = &["true", "false", "nullptr", "NULL"];

const CSHARP_KEYWORDS: &[&str] = &[
    "abstract",
    "as",
    "base",
    "bool",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "checked",
    "class",
    "const",
    "continue",
    "decimal",
    "default",
    "delegate",
    "do",
    "double",
    "else",
    "enum",
    "event",
    "explicit",
    "extern",
    "finally",
    "fixed",
    "float",
    "for",
    "foreach",
    "goto",
    "if",
    "implicit",
    "in",
    "int",
    "interface",
    "internal",
    "is",
    "lock",
    "long",
    "namespace",
    "new",
    "object",
    "operator",
    "out",
    "override",
    "params",
    "private",
    "protected",
    "public",
    "readonly",
    "ref",
    "return",
    "sbyte",
    "sealed",
    "short",
    "sizeof",
    "stackalloc",
    "static",
    "string",
    "struct",
    "switch",
    "this",
    "throw",
    "try",
    "typeof",
    "uint",
    "ulong",
    "unchecked",
    "unsafe",
    "ushort",
    "using",
    "virtual",
    "void",
    "volatile",
    "while",
    "var",
    "async",
    "await",
    "dynamic",
    "get",
    "set",
    "init",
    "partial",
    "record",
    "required",
    "yield",
    "when",
    "nameof",
];
const CSHARP_BUILTINS: &[&str] = &[
    "Console",
    "String",
    "Int32",
    "Int64",
    "Double",
    "Boolean",
    "Object",
    "Math",
    "List",
    "Dictionary",
    "HashSet",
    "StringBuilder",
    "Task",
    "Exception",
    "Enumerable",
];
const CSHARP_LITERALS: &[&str] = &["true", "false", "null"];

const KOTLIN_KEYWORDS: &[&str] = &[
    "as",
    "break",
    "class",
    "continue",
    "do",
    "else",
    "for",
    "fun",
    "if",
    "in",
    "interface",
    "is",
    "object",
    "package",
    "return",
    "super",
    "this",
    "throw",
    "try",
    "typealias",
    "typeof",
    "val",
    "var",
    "when",
    "while",
    "by",
    "catch",
    "constructor",
    "delegate",
    "dynamic",
    "field",
    "file",
    "finally",
    "get",
    "import",
    "init",
    "param",
    "property",
    "receiver",
    "set",
    "setparam",
    "where",
    "actual",
    "abstract",
    "annotation",
    "companion",
    "const",
    "crossinline",
    "data",
    "enum",
    "expect",
    "external",
    "final",
    "infix",
    "inline",
    "inner",
    "internal",
    "lateinit",
    "noinline",
    "open",
    "operator",
    "out",
    "override",
    "private",
    "protected",
    "public",
    "reified",
    "sealed",
    "suspend",
    "tailrec",
    "vararg",
];
const KOTLIN_BUILTINS: &[&str] = &[
    "println",
    "print",
    "listOf",
    "mapOf",
    "setOf",
    "mutableListOf",
    "arrayOf",
    "Int",
    "Long",
    "Double",
    "Float",
    "Boolean",
    "String",
    "Char",
    "Any",
    "Unit",
    "Nothing",
    "List",
    "Map",
    "Set",
    "Array",
    "Pair",
    "Triple",
    "also",
    "apply",
    "let",
    "run",
    "with",
];
const KOTLIN_LITERALS: &[&str] = &["true", "false", "null"];

const SWIFT_KEYWORDS: &[&str] = &[
    "associatedtype",
    "class",
    "deinit",
    "enum",
    "extension",
    "func",
    "import",
    "init",
    "inout",
    "internal",
    "let",
    "operator",
    "private",
    "precedencegroup",
    "protocol",
    "public",
    "rethrows",
    "static",
    "struct",
    "subscript",
    "typealias",
    "var",
    "break",
    "case",
    "continue",
    "default",
    "defer",
    "do",
    "else",
    "fallthrough",
    "for",
    "guard",
    "if",
    "in",
    "repeat",
    "return",
    "switch",
    "where",
    "while",
    "as",
    "Any",
    "catch",
    "is",
    "super",
    "self",
    "Self",
    "throw",
    "throws",
    "try",
    "async",
    "await",
    "actor",
    "some",
    "any",
    "nonisolated",
    "isolated",
    "consuming",
    "borrowing",
    "package",
    "final",
    "open",
    "override",
    "required",
    "convenience",
    "dynamic",
    "lazy",
    "weak",
    "unowned",
    "mutating",
    "nonmutating",
    "indirect",
    "optional",
];
const SWIFT_BUILTINS: &[&str] = &[
    "print",
    "String",
    "Int",
    "Double",
    "Float",
    "Bool",
    "Array",
    "Dictionary",
    "Set",
    "Optional",
    "Result",
    "Foundation",
    "max",
    "min",
    "abs",
];
const SWIFT_LITERALS: &[&str] = &["true", "false", "nil"];

const GO_KEYWORDS: &[&str] = &[
    "break",
    "default",
    "func",
    "interface",
    "select",
    "case",
    "defer",
    "go",
    "map",
    "struct",
    "chan",
    "else",
    "goto",
    "package",
    "switch",
    "const",
    "fallthrough",
    "if",
    "range",
    "type",
    "continue",
    "for",
    "import",
    "return",
    "var",
];
const GO_BUILTINS: &[&str] = &[
    "append",
    "cap",
    "close",
    "complex",
    "copy",
    "delete",
    "imag",
    "len",
    "make",
    "new",
    "panic",
    "print",
    "println",
    "real",
    "recover",
    "error",
    "string",
    "int",
    "int8",
    "int16",
    "int32",
    "int64",
    "uint",
    "uint8",
    "uint16",
    "uint32",
    "uint64",
    "uintptr",
    "byte",
    "rune",
    "float32",
    "float64",
    "complex64",
    "complex128",
    "bool",
];
const GO_LITERALS: &[&str] = &["true", "false", "nil", "iota"];

const JS_RULES: CodeRules = CodeRules {
    keywords: JS_KEYWORDS,
    builtins: JS_BUILTINS,
    literals: JS_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: true,
    at_keyword: false,
    macro_bang: false,
    hash_directive: false,
    pascal_type: true,
};
const JAVA_RULES: CodeRules = CodeRules {
    keywords: JAVA_KEYWORDS,
    builtins: JAVA_BUILTINS,
    literals: JAVA_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: false,
    at_keyword: true,
    macro_bang: false,
    hash_directive: false,
    pascal_type: true,
};
const C_RULES: CodeRules = CodeRules {
    keywords: C_KEYWORDS,
    builtins: C_BUILTINS,
    literals: C_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: false,
    at_keyword: false,
    macro_bang: false,
    hash_directive: true,
    pascal_type: false,
};
const CSHARP_RULES: CodeRules = CodeRules {
    keywords: CSHARP_KEYWORDS,
    builtins: CSHARP_BUILTINS,
    literals: CSHARP_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: false,
    at_keyword: false,
    macro_bang: false,
    hash_directive: false,
    pascal_type: true,
};
const KOTLIN_RULES: CodeRules = CodeRules {
    keywords: KOTLIN_KEYWORDS,
    builtins: KOTLIN_BUILTINS,
    literals: KOTLIN_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: false,
    at_keyword: true,
    macro_bang: false,
    hash_directive: false,
    pascal_type: true,
};
const SWIFT_RULES: CodeRules = CodeRules {
    keywords: SWIFT_KEYWORDS,
    builtins: SWIFT_BUILTINS,
    literals: SWIFT_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: false,
    at_keyword: true,
    macro_bang: false,
    hash_directive: false,
    pascal_type: true,
};
const GO_RULES: CodeRules = CodeRules {
    keywords: GO_KEYWORDS,
    builtins: GO_BUILTINS,
    literals: GO_LITERALS,
    line_comment: Some("//"),
    block_comment: true,
    backtick: true,
    at_keyword: false,
    macro_bang: false,
    hash_directive: false,
    pascal_type: false,
};

fn name_trigger_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "function"
            | "func"
            | "class"
            | "struct"
            | "interface"
            | "enum"
            | "trait"
            | "type"
            | "namespace"
            | "record"
            | "actor"
            | "protocol"
            | "extension"
            | "module"
            | "object"
            | "def"
    )
}

fn scan_code(line: &str, rules: &CodeRules) -> Vec<(Range<usize>, HlKind)> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut after_name_keyword = false;
    let first_non_ws = line.len() - line.trim_start().len();
    while index < line.len() {
        let rest = &line[index..];
        if let Some(marker) = rules.line_comment
            && !marker.is_empty()
            && rest.starts_with(marker)
        {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rules.block_comment
            && let Some(end) = block_comment_end(rest, index)
        {
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if rules.hash_directive && index == first_non_ws && rest.starts_with('#') {
            tokens.push((index..line.len(), HlKind::Meta));
            break;
        }
        let ch = rest.chars().next().unwrap();
        if ch == '"' || ch == '\'' || (rules.backtick && ch == '`') {
            let end = scan_quoted(line, index, true);
            tokens.push((index..end, HlKind::String));
            index = end;
            after_name_keyword = false;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.' && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()))
        {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            after_name_keyword = false;
            continue;
        }
        if rules.at_keyword && ch == '@' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            if end > index + 1 {
                tokens.push((index..end, HlKind::Meta));
                index = end;
                continue;
            }
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let followed_bang = rules.macro_bang && next_char(line, end) == Some('!');
            let followed_paren = {
                let mut probe = end;
                while probe < line.len()
                    && next_char(line, probe).is_some_and(|c| c == ' ' || c == '\t')
                {
                    probe += 1;
                }
                next_char(line, probe) == Some('(')
            };
            let kind = if after_name_keyword {
                Some(HlKind::Title)
            } else if rules.literals.contains(&word) {
                Some(HlKind::Literal)
            } else if rules.keywords.contains(&word) {
                Some(HlKind::Keyword)
            } else if rules.builtins.contains(&word) {
                Some(HlKind::Builtin)
            } else if followed_bang || followed_paren {
                Some(HlKind::Title)
            } else if rules.pascal_type && is_pascal_case(word) {
                Some(HlKind::Type)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            after_name_keyword = name_trigger_keyword(word) && rules.keywords.contains(&word);
            index = end;
            continue;
        }
        if !ch.is_whitespace() {
            after_name_keyword = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_rust(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "as",
        "async",
        "await",
        "break",
        "const",
        "continue",
        "crate",
        "dyn",
        "else",
        "enum",
        "extern",
        "fn",
        "for",
        "if",
        "impl",
        "in",
        "let",
        "loop",
        "match",
        "mod",
        "move",
        "mut",
        "pub",
        "ref",
        "return",
        "self",
        "Self",
        "static",
        "struct",
        "super",
        "trait",
        "type",
        "unsafe",
        "use",
        "where",
        "while",
        "union",
        "macro_rules",
        "yield",
    ];
    const BUILTINS: &[&str] = &[
        "Option",
        "Result",
        "Some",
        "None",
        "Ok",
        "Err",
        "Vec",
        "String",
        "Box",
        "Rc",
        "Arc",
        "Cell",
        "RefCell",
        "HashMap",
        "HashSet",
        "BTreeMap",
        "println",
        "print",
        "eprintln",
        "format",
        "vec",
        "panic",
        "assert",
        "assert_eq",
        "assert_ne",
        "todo",
        "unreachable",
        "matches",
        "write",
        "writeln",
        "include_str",
        "include_bytes",
        "env",
        "cfg",
    ];
    const TYPES: &[&str] = &[
        "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize",
        "f32", "f64", "bool", "char", "str",
    ];
    const LITERALS: &[&str] = &["true", "false"];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut after_fn = false;
    let first_non_ws = line.len() - line.trim_start().len();
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("//") {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rest.starts_with("/*") {
            let end = block_comment_end(rest, index).unwrap_or(line.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if ch == '#'
            && idx_is_attr_start(line, index, first_non_ws)
            && (rest.starts_with("#[") || rest.starts_with("#!["))
            && let Some(close) = rest.find(']')
        {
            tokens.push((index..index + close + 1, HlKind::Meta));
            index += close + 1;
            continue;
        }
        if ch == 'r' && (rest.starts_with("r\"") || rest.starts_with("r#")) {
            let mut probe = index + 1;
            let mut hashes = 0usize;
            while line[probe..].starts_with('#') {
                hashes += 1;
                probe += 1;
            }
            if line[probe..].starts_with('"') {
                let close = format!("\"{}", "#".repeat(hashes));
                let end = line[probe + 1..]
                    .find(&close)
                    .map(|offset| probe + 1 + offset + close.len())
                    .unwrap_or(line.len());
                tokens.push((index..end, HlKind::String));
                index = end;
                continue;
            }
        }
        if ch == 'b' && rest.starts_with("b\"") {
            let end = scan_quoted(line, index + 1, true);
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '"' {
            let end = scan_quoted(line, index, true);
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '\'' {
            let after = &rest[1..];
            let mut chars = after.chars();
            if let Some(first) = chars.next() {
                if first == '\\' {
                    let end = scan_quoted(line, index, true);
                    tokens.push((index..end, HlKind::String));
                    index = end;
                    continue;
                }
                if chars.next() == Some('\'') {
                    let end = index + 1 + first.len_utf8() + 1;
                    tokens.push((index..end, HlKind::String));
                    index = end;
                    continue;
                }
                if first == '_' || first.is_alphabetic() {
                    let mut end = index + 1 + first.len_utf8();
                    while end < line.len() {
                        let next = next_char(line, end).unwrap();
                        if next == '_' || next.is_alphanumeric() {
                            end += next.len_utf8();
                        } else {
                            break;
                        }
                    }
                    tokens.push((index..end, HlKind::Attr));
                    index = end;
                    continue;
                }
            }
            index += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let followed_bang = next_char(line, end) == Some('!');
            let kind = if after_fn {
                Some(HlKind::Title)
            } else if LITERALS.contains(&word) {
                Some(HlKind::Literal)
            } else if KEYWORDS.contains(&word) {
                Some(HlKind::Keyword)
            } else if TYPES.contains(&word) {
                Some(HlKind::Type)
            } else if followed_bang {
                Some(HlKind::Title)
            } else if BUILTINS.contains(&word) {
                Some(HlKind::Builtin)
            } else if is_pascal_case(word) {
                Some(HlKind::Type)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            after_fn = word == "fn";
            index = end;
            continue;
        }
        if !ch.is_whitespace() {
            after_fn = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn idx_is_attr_start(line: &str, index: usize, first_non_ws: usize) -> bool {
    if index == first_non_ws {
        return true;
    }
    line[..index]
        .chars()
        .last()
        .is_some_and(|c| c.is_whitespace())
}

fn scan_python(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
        "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
        "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with",
        "yield", "match", "case",
    ];
    const BUILTINS: &[&str] = &[
        "print",
        "len",
        "range",
        "str",
        "int",
        "float",
        "bool",
        "list",
        "dict",
        "set",
        "tuple",
        "object",
        "type",
        "sum",
        "min",
        "max",
        "abs",
        "open",
        "input",
        "sorted",
        "reversed",
        "enumerate",
        "zip",
        "map",
        "filter",
        "any",
        "all",
        "isinstance",
        "issubclass",
        "super",
        "self",
        "cls",
        "Exception",
        "ValueError",
        "TypeError",
        "KeyError",
        "ImportError",
        "RuntimeError",
        "getattr",
        "setattr",
        "hasattr",
        "iter",
        "next",
        "id",
        "hash",
        "repr",
        "format",
        "help",
        "dir",
        "vars",
        "globals",
        "locals",
        "callable",
        "slice",
        "classmethod",
        "staticmethod",
        "property",
        "True",
        "False",
        "None",
    ];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut after_def = false;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#' {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rest.starts_with("\"\"\"") || rest.starts_with("'''") {
            let delim = &rest[..3];
            let end = rest[3..]
                .find(delim)
                .map(|offset| index + 3 + offset + 3)
                .unwrap_or(line.len());
            tokens.push((index..end, HlKind::String));
            index = end;
            after_def = false;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(line, index, true);
            tokens.push((index..end, HlKind::String));
            index = end;
            after_def = false;
            continue;
        }
        if ch == '@' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '.' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            if end > index + 1 {
                tokens.push((index..end, HlKind::Meta));
                index = end;
                continue;
            }
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            after_def = false;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let followed_paren = {
                let mut probe = end;
                while probe < line.len() && line[probe..].starts_with(' ') {
                    probe += 1;
                }
                next_char(line, probe) == Some('(')
            };
            let kind = if after_def {
                Some(HlKind::Title)
            } else if matches!(word, "True" | "False" | "None") {
                Some(HlKind::Literal)
            } else if KEYWORDS.contains(&word) {
                Some(HlKind::Keyword)
            } else if BUILTINS.contains(&word) {
                Some(HlKind::Builtin)
            } else if followed_paren {
                Some(HlKind::Title)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            after_def = word == "def" || word == "class";
            index = end;
            continue;
        }
        if !ch.is_whitespace() {
            after_def = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_bash(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
        "function", "in", "select", "time", "coproc", "return", "exit", "local", "export",
        "readonly", "declare", "typeset", "unset", "shift", "source", "alias", "unalias", "eval",
        "exec", "trap", "set", "test", "command", "builtin",
    ];
    const BUILTINS: &[&str] = &[
        "echo", "printf", "cd", "pwd", "ls", "cat", "grep", "egrep", "fgrep", "sed", "awk",
        "mkdir", "rmdir", "rm", "cp", "mv", "touch", "chmod", "chown", "curl", "wget", "git",
        "cargo", "npm", "node", "python", "python3", "sudo", "apt", "brew", "tar", "unzip", "find",
        "xargs", "head", "tail", "sort", "uniq", "wc", "cut", "tr", "tee", "kill", "ps", "sleep",
        "read", "expr", "basename", "dirname", "realpath", "which", "true", "false",
    ];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#'
            && (index == 0
                || line[..index]
                    .chars()
                    .last()
                    .is_some_and(|c| c == ' ' || c == '\t'))
        {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if ch == '\'' {
            let end = scan_quoted(line, index, false);
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '"' {
            let end = scan_quoted(line, index, true);
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '$' {
            let mut end = index + 1;
            if line[end..].starts_with('{') || line[end..].starts_with('(') {
                let close = if line[end..].starts_with('{') {
                    '}'
                } else {
                    ')'
                };
                if let Some(offset) = line[end..].find(close) {
                    end = end + offset + 1;
                } else {
                    end = line.len();
                }
            } else {
                while end < line.len() {
                    let next = next_char(line, end).unwrap();
                    if next == '_'
                        || next.is_alphanumeric()
                        || matches!(next, '?' | '@' | '#' | '*' | '$' | '!')
                    {
                        end += next.len_utf8();
                    } else {
                        break;
                    }
                }
            }
            tokens.push((index..end, HlKind::Builtin));
            index = end;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let kind = if matches!(word, "true" | "false") {
                Some(HlKind::Literal)
            } else if KEYWORDS.contains(&word) {
                Some(HlKind::Keyword)
            } else if BUILTINS.contains(&word) {
                Some(HlKind::Builtin)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            index = end;
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_json(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("//") {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rest.starts_with("/*") {
            let end = block_comment_end(rest, index).unwrap_or(line.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if ch == '"' {
            let end = scan_quoted(line, index, true);
            let mut probe = end;
            while probe < line.len() && next_char(line, probe).is_some_and(|c| c.is_whitespace()) {
                probe += next_char(line, probe).unwrap().len_utf8();
            }
            let kind = if next_char(line, probe) == Some(':') {
                HlKind::Attr
            } else {
                HlKind::String
            };
            tokens.push((index..end, kind));
            index = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '-' && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()))
        {
            let start = index;
            let mut end = index + if ch == '-' { 1 } else { 0 };
            end = scan_number(line, end);
            tokens.push((start..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let kind = if matches!(word, "true" | "false" | "null") {
                HlKind::Literal
            } else {
                HlKind::Meta
            };
            tokens.push((index..end, kind));
            index = end;
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_yaml(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let trimmed = line.trim();
    if trimmed == "---" || trimmed == "..." {
        return vec![(0..line.len(), HlKind::Meta)];
    }
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut expect_key = true;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#'
            && (index == 0
                || line[..index]
                    .chars()
                    .last()
                    .is_some_and(|c| c == ' ' || c == '\t'))
        {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(line, index, ch == '"');
            let mut probe = end;
            while probe < line.len() && line[probe..].starts_with(' ') {
                probe += 1;
            }
            let kind = if expect_key && next_char(line, probe) == Some(':') {
                HlKind::Attr
            } else {
                HlKind::String
            };
            tokens.push((index..end, kind));
            index = end;
            expect_key = false;
            continue;
        }
        if ch == '-' && line[..index].trim().is_empty() && (rest == "-" || rest.starts_with("- ")) {
            tokens.push((index..index + 1, HlKind::Keyword));
            index += 1;
            expect_key = true;
            continue;
        }
        if ch == '!' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if next.is_whitespace() {
                    break;
                }
                end += next.len_utf8();
            }
            tokens.push((index..end, HlKind::Meta));
            index = end;
            continue;
        }
        if ch == '&' || ch == '*' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            if end > index + 1 {
                tokens.push((index..end, HlKind::Builtin));
                index = end;
                continue;
            }
        }
        if ch.is_ascii_digit()
            || ((ch == '-' || ch == '+')
                && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()))
        {
            let start = index;
            let mut end = index + if ch == '-' || ch == '+' { 1 } else { 0 };
            end = scan_number(line, end);
            tokens.push((start..end, HlKind::Number));
            index = end;
            expect_key = false;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' || next == '.' || next == '/' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let mut probe = end;
            while probe < line.len()
                && next_char(line, probe).is_some_and(|c| c == ' ' || c == '\t')
            {
                probe += 1;
            }
            let followed_colon =
                next_char(line, probe) == Some(':') && !line[probe..].starts_with("://");
            let lower = word.to_ascii_lowercase();
            let kind = if followed_colon && expect_key {
                Some(HlKind::Attr)
            } else if matches!(
                lower.as_str(),
                "true" | "false" | "null" | "yes" | "no" | "on" | "off"
            ) {
                Some(HlKind::Literal)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            index = if followed_colon { probe } else { end };
            expect_key = false;
            continue;
        }
        if ch == ':' {
            expect_key = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_sql(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "SELECT",
        "FROM",
        "WHERE",
        "INSERT",
        "INTO",
        "VALUES",
        "UPDATE",
        "SET",
        "DELETE",
        "CREATE",
        "TABLE",
        "ALTER",
        "DROP",
        "INDEX",
        "VIEW",
        "JOIN",
        "INNER",
        "LEFT",
        "RIGHT",
        "OUTER",
        "FULL",
        "ON",
        "AS",
        "AND",
        "OR",
        "NOT",
        "NULL",
        "IS",
        "IN",
        "LIKE",
        "BETWEEN",
        "GROUP",
        "BY",
        "ORDER",
        "HAVING",
        "LIMIT",
        "OFFSET",
        "UNION",
        "ALL",
        "DISTINCT",
        "CASE",
        "WHEN",
        "THEN",
        "ELSE",
        "END",
        "EXISTS",
        "PRIMARY",
        "KEY",
        "FOREIGN",
        "REFERENCES",
        "DEFAULT",
        "UNIQUE",
        "CHECK",
        "CONSTRAINT",
        "AUTO_INCREMENT",
        "DESC",
        "ASC",
        "COUNT",
        "SUM",
        "AVG",
        "MIN",
        "MAX",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "TRANSACTION",
        "IF",
        "REPLACE",
        "TRIGGER",
        "PROCEDURE",
        "FUNCTION",
        "RETURNS",
        "RETURN",
        "DECLARE",
        "GRANT",
        "REVOKE",
        "WITH",
        "USING",
        "OVER",
        "PARTITION",
        "WINDOW",
        "TRUE",
        "FALSE",
    ];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("--") {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rest.starts_with("/*") {
            let end = block_comment_end(rest, index).unwrap_or(line.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if ch == '\'' || ch == '"' || ch == '`' {
            let end = scan_quoted(line, index, ch == '\'');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let upper = word.to_ascii_uppercase();
            let kind = if KEYWORDS.contains(&upper.as_str()) {
                Some(HlKind::Keyword)
            } else if next_char(line, end) == Some('(') {
                Some(HlKind::Title)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            index = end;
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_css(line: &str) -> Vec<(Range<usize>, HlKind)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Selector,
        Decl,
    }
    let trimmed = line.trim_start();
    let mut mode = if trimmed.is_empty() || trimmed.starts_with('@') {
        Mode::Selector
    } else if !trimmed.contains('{')
        && trimmed.contains(':')
        && !trimmed.starts_with('.')
        && !trimmed.starts_with('#')
        && !trimmed.starts_with(':')
        && !trimmed.ends_with(',')
    {
        Mode::Decl
    } else {
        Mode::Selector
    };
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("/*") {
            let end = block_comment_end(rest, index).unwrap_or(line.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(line, index, ch == '"');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '{' {
            mode = Mode::Decl;
            index += 1;
            continue;
        }
        if ch == '}' {
            mode = Mode::Selector;
            index += 1;
            continue;
        }
        if ch == '@' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((index..end, HlKind::Keyword));
            index = end;
            continue;
        }
        if ch == '#' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if next.is_ascii_alphanumeric() || next == '%' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let hex_part = &line[index + 1..end];
            let is_hex = !hex_part.is_empty()
                && hex_part.chars().all(|c| c.is_ascii_hexdigit())
                && hex_part.len() <= 8;
            if is_hex {
                tokens.push((index..end, HlKind::Number));
            } else if mode == Mode::Selector {
                tokens.push((index..end, HlKind::Tag));
            }
            index = end;
            continue;
        }
        if ch == '!' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((index..end, HlKind::Keyword));
            index = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.' && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()))
        {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ch == '-' && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()) {
            let start = index;
            let end = scan_number(line, index + 1);
            tokens.push((start..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) || ch == '-' {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let mut probe = end;
            while probe < line.len()
                && next_char(line, probe).is_some_and(|c| c == ' ' || c == '\t')
            {
                probe += 1;
            }
            let followed_paren = next_char(line, probe) == Some('(');
            match mode {
                Mode::Selector => tokens.push((index..end, HlKind::Tag)),
                Mode::Decl => {
                    if followed_paren {
                        tokens.push((index..end, HlKind::Title));
                    } else if next_char(line, probe) == Some(':') {
                        tokens.push((index..end, HlKind::Attr));
                    }
                }
            }
            index = end;
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_html(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after
                .find("-->")
                .map(|offset| index + 4 + offset + 3)
                .unwrap_or(index + rest.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if rest.starts_with("<!") {
            let end = rest
                .find('>')
                .map(|offset| index + offset + 1)
                .unwrap_or(line.len());
            tokens.push((index..end, HlKind::Meta));
            index = end;
            continue;
        }
        if ch == '&'
            && let Some(semi) = rest.find(';')
            && semi > 1
            && semi < 12
        {
            let entity = &rest[1..semi];
            if entity
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '#')
            {
                tokens.push((index..index + semi + 1, HlKind::Literal));
                index += semi + 1;
                continue;
            }
        }
        if ch == '<' {
            let mut probe = index + 1;
            if line[probe..].starts_with('/') {
                probe += 1;
            }
            let name_start = probe;
            while probe < line.len() {
                let next = next_char(line, probe).unwrap();
                if next.is_ascii_alphanumeric() || matches!(next, '-' | ':' | '_') {
                    probe += next.len_utf8();
                } else {
                    break;
                }
            }
            if probe > name_start {
                tokens.push((index..probe, HlKind::Tag));
                index = probe;
                while index < line.len() {
                    let inner_rest = &line[index..];
                    let inner_ch = inner_rest.chars().next().unwrap();
                    if inner_ch == '>' {
                        index += 1;
                        break;
                    }
                    if inner_ch == '/' {
                        index += 1;
                        continue;
                    }
                    if inner_ch.is_whitespace() {
                        index += inner_ch.len_utf8();
                        continue;
                    }
                    if inner_ch == '"' || inner_ch == '\'' {
                        let end = scan_quoted(line, index, false);
                        tokens.push((index..end, HlKind::String));
                        index = end;
                        continue;
                    }
                    if inner_ch == '=' {
                        index += 1;
                        continue;
                    }
                    if ident_start(inner_ch) || matches!(inner_ch, '-' | ':' | '@' | '.') {
                        let start = index;
                        let mut end = index + inner_ch.len_utf8();
                        while end < line.len() {
                            let next = next_char(line, end).unwrap();
                            if ident_continue(next) || matches!(next, '-' | ':' | '.') {
                                end += next.len_utf8();
                            } else {
                                break;
                            }
                        }
                        let is_value = line[..start].trim_end().ends_with('=');
                        tokens.push((
                            start..end,
                            if is_value {
                                HlKind::String
                            } else {
                                HlKind::Attr
                            },
                        ));
                        index = end;
                        continue;
                    }
                    index += inner_ch.len_utf8();
                }
                continue;
            }
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn markdown_list_prefix(text: &str) -> Option<usize> {
    for marker in ["- ", "* ", "+ "] {
        if text.starts_with(marker) {
            return Some(marker.len());
        }
    }
    let digits = text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && text[digits..].starts_with(". ") {
        return Some(digits + 2);
    }
    None
}

fn scan_markdown(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        return vec![(0..line.len(), HlKind::Meta)];
    }
    if heading_level(line).is_some() {
        return vec![(0..line.len(), HlKind::Title)];
    }
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let first_non_ws = line.len() - trimmed.len();
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '`' {
            let ticks = rest.chars().take_while(|c| *c == '`').count();
            let delim = "`".repeat(ticks);
            if let Some(close) = rest[ticks..].find(&delim) {
                let end = index + ticks + close + ticks;
                tokens.push((index..end, HlKind::String));
                index = end;
                continue;
            }
        }
        if rest.starts_with("**") || rest.starts_with("__") {
            let delim = &rest[..2];
            if let Some(close) = rest[2..].find(delim) {
                let end = index + 2 + close + 2;
                tokens.push((index..end, HlKind::Title));
                index = end;
                continue;
            }
        }
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let length = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let segment = &rest[..length];
            let trimmed_segment = segment.trim_end_matches([')', ',', ']', '.', ';']);
            let end = index + trimmed_segment.len();
            if end > index {
                tokens.push((index..end, HlKind::Attr));
                index = end;
                continue;
            }
        }
        if ch == '['
            && let Some(close) = rest.find("](")
            && let Some(end_paren) = rest[close + 2..].find(')')
        {
            let end = index + close + 2 + end_paren + 1;
            tokens.push((index..end, HlKind::Attr));
            index = end;
            continue;
        }
        if index == first_non_ws {
            if rest.starts_with('>') {
                tokens.push((index..index + 1, HlKind::Meta));
                index += 1;
                continue;
            }
            if let Some(prefix) = markdown_list_prefix(rest) {
                tokens.push((index..index + prefix, HlKind::Keyword));
                index += prefix;
                continue;
            }
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_diff(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("+++")
        || trimmed.starts_with("---")
        || trimmed.starts_with("@@")
        || trimmed.starts_with("diff ")
        || trimmed.starts_with("index ")
    {
        vec![(0..line.len(), HlKind::Meta)]
    } else if trimmed.starts_with('+') {
        vec![(0..line.len(), HlKind::Added)]
    } else if trimmed.starts_with('-') {
        vec![(0..line.len(), HlKind::Deleted)]
    } else {
        fill_gaps(line, Vec::new())
    }
}

fn scan_ini(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let trimmed = line.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        return vec![(0..line.len(), HlKind::Title)];
    }
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut seen_key = false;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#' || ch == ';' {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(line, index, ch == '"');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '-' && next_char(line, index + 1).is_some_and(|next| next.is_ascii_digit()))
        {
            let start = index;
            let end = if ch == '-' {
                scan_number(line, index + 1)
            } else {
                scan_number(line, index)
            };
            tokens.push((start..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) || ch == '-' || ch == '.' {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) || next == '-' || next == '.' || next == '/' {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let mut probe = end;
            while probe < line.len()
                && next_char(line, probe).is_some_and(|c| c == ' ' || c == '\t')
            {
                probe += 1;
            }
            let is_key = !seen_key && next_char(line, probe) == Some('=');
            let lower = word.to_ascii_lowercase();
            let kind = if is_key {
                seen_key = true;
                Some(HlKind::Attr)
            } else if matches!(
                lower.as_str(),
                "true" | "false" | "yes" | "no" | "on" | "off" | "null"
            ) {
                Some(HlKind::Literal)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            index = if is_key { probe } else { end };
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_dockerfile(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const INSTRUCTIONS: &[&str] = &[
        "FROM",
        "RUN",
        "CMD",
        "LABEL",
        "MAINTAINER",
        "EXPOSE",
        "ENV",
        "ADD",
        "COPY",
        "ENTRYPOINT",
        "VOLUME",
        "USER",
        "WORKDIR",
        "ARG",
        "ONBUILD",
        "STOPSIGNAL",
        "HEALTHCHECK",
        "SHELL",
    ];
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![(0..line.len(), HlKind::Comment)];
    }
    let indent = line.len() - trimmed.len();
    let word_len = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let first = &trimmed[..word_len];
    if INSTRUCTIONS.contains(&first.to_ascii_uppercase().as_str()) {
        let offset = indent + word_len;
        let mut tokens = vec![(indent..offset, HlKind::Keyword)];
        for (range, kind) in scan_bash(&line[offset..]) {
            if kind != HlKind::Plain {
                tokens.push((range.start + offset..range.end + offset, kind));
            }
        }
        return fill_gaps(line, tokens);
    }
    scan_bash(line)
}

fn scan_makefile(line: &str) -> Vec<(Range<usize>, HlKind)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return vec![(0..line.len(), HlKind::Comment)];
    }
    if let Some(stripped) = line.strip_prefix('\t') {
        let mut tokens = vec![(0..1, HlKind::Plain)];
        for (range, kind) in scan_bash(stripped) {
            if kind != HlKind::Plain {
                tokens.push((range.start + 1..range.end + 1, kind));
            }
        }
        return fill_gaps(line, tokens);
    }
    let mut tokens = Vec::new();
    let first_non_ws = line.len() - trimmed.len();
    if let Some(colon) = line.find(':') {
        let before = &line[..colon];
        if !before.contains('=') && !line[colon..].starts_with(":=") {
            let target_end = before.trim_end().len();
            if target_end > first_non_ws {
                tokens.push((first_non_ws..target_end, HlKind::Title));
            }
        }
    }
    let mut index = 0usize;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#' {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if ch == '$' {
            let mut end = index + 1;
            if line[end..].starts_with('(') || line[end..].starts_with('{') {
                let close = if line[end..].starts_with('(') {
                    ')'
                } else {
                    '}'
                };
                if let Some(offset) = line[end..].find(close) {
                    end = end + offset + 1;
                } else {
                    end = line.len();
                }
            } else if end < line.len() {
                end += next_char(line, end).unwrap().len_utf8();
            }
            tokens.push((index..end, HlKind::Builtin));
            index = end;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let end = scan_quoted(line, index, ch == '"');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_php(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "abstract",
        "and",
        "array",
        "as",
        "break",
        "callable",
        "case",
        "catch",
        "class",
        "clone",
        "const",
        "continue",
        "declare",
        "default",
        "die",
        "do",
        "echo",
        "else",
        "elseif",
        "empty",
        "enddeclare",
        "endfor",
        "endforeach",
        "endif",
        "endswitch",
        "endwhile",
        "eval",
        "exit",
        "extends",
        "final",
        "finally",
        "fn",
        "for",
        "foreach",
        "function",
        "global",
        "goto",
        "if",
        "implements",
        "include",
        "include_once",
        "instanceof",
        "insteadof",
        "interface",
        "isset",
        "list",
        "match",
        "namespace",
        "new",
        "or",
        "print",
        "private",
        "protected",
        "public",
        "readonly",
        "require",
        "require_once",
        "return",
        "static",
        "switch",
        "throw",
        "trait",
        "try",
        "unset",
        "use",
        "var",
        "while",
        "xor",
        "yield",
    ];
    const BUILTINS: &[&str] = &[
        "print_r",
        "var_dump",
        "count",
        "strlen",
        "str_replace",
        "preg_match",
        "implode",
        "explode",
        "array_map",
        "array_filter",
        "json_encode",
        "json_decode",
    ];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut after_fn = false;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if rest.starts_with("<?php") || rest.starts_with("<?=") || rest.starts_with("?>") {
            let length = if rest.starts_with("<?=") {
                3
            } else if rest.starts_with("<?php") {
                5
            } else {
                2
            };
            tokens.push((index..index + length, HlKind::Meta));
            index += length;
            continue;
        }
        if rest.starts_with("//") || (ch == '#' && !rest.starts_with("#[")) {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if rest.starts_with("/*") {
            let end = block_comment_end(rest, index).unwrap_or(line.len());
            tokens.push((index..end, HlKind::Comment));
            index = end;
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            let end = scan_quoted(line, index, ch != '\'');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '$' {
            let mut end = index + 1;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((index..end, HlKind::Attr));
            index = end;
            after_fn = false;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[index..end];
            let mut probe = end;
            while probe < line.len()
                && next_char(line, probe).is_some_and(|c| c == ' ' || c == '\t')
            {
                probe += 1;
            }
            let followed_paren = next_char(line, probe) == Some('(');
            let lower = word.to_ascii_lowercase();
            let kind = if after_fn {
                Some(HlKind::Title)
            } else if matches!(lower.as_str(), "true" | "false" | "null") {
                Some(HlKind::Literal)
            } else if KEYWORDS.contains(&lower.as_str()) {
                Some(HlKind::Keyword)
            } else if BUILTINS.contains(&lower.as_str()) {
                Some(HlKind::Builtin)
            } else if followed_paren {
                Some(HlKind::Title)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            after_fn = word.eq_ignore_ascii_case("function") || word.eq_ignore_ascii_case("class");
            index = end;
            continue;
        }
        if !ch.is_whitespace() {
            after_fn = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn scan_ruby(line: &str) -> Vec<(Range<usize>, HlKind)> {
    const KEYWORDS: &[&str] = &[
        "alias",
        "and",
        "begin",
        "break",
        "case",
        "class",
        "def",
        "do",
        "else",
        "elsif",
        "end",
        "ensure",
        "for",
        "if",
        "in",
        "module",
        "next",
        "not",
        "or",
        "redo",
        "rescue",
        "retry",
        "return",
        "self",
        "super",
        "then",
        "undef",
        "unless",
        "until",
        "when",
        "while",
        "yield",
        "require",
        "require_relative",
        "include",
        "extend",
        "attr_accessor",
        "attr_reader",
        "attr_writer",
    ];
    const BUILTINS: &[&str] = &[
        "puts", "print", "p", "raise", "loop", "proc", "lambda", "format", "sprintf", "gets",
        "exit", "sleep", "rand", "Array", "Hash", "String", "Integer", "Float", "Symbol", "Time",
        "File", "Dir",
    ];
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut after_def = false;
    while index < line.len() {
        let rest = &line[index..];
        let ch = rest.chars().next().unwrap();
        if ch == '#' {
            tokens.push((index..line.len(), HlKind::Comment));
            break;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            let end = scan_quoted(line, index, ch != '\'');
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch == '@' || ch == '$' {
            let mut end = index + 1;
            if line[end..].starts_with('@') {
                end += 1;
            }
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((index..end, HlKind::Attr));
            index = end;
            continue;
        }
        if ch == ':' && next_char(line, index + 1).is_some_and(ident_start) {
            let mut end = index + 2;
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            tokens.push((index..end, HlKind::String));
            index = end;
            continue;
        }
        if ch.is_ascii_digit() {
            let end = scan_number(line, index);
            tokens.push((index..end, HlKind::Number));
            index = end;
            continue;
        }
        if ident_start(ch) {
            let mut end = index + ch.len_utf8();
            while end < line.len() {
                let next = next_char(line, end).unwrap();
                if ident_continue(next) {
                    end += next.len_utf8();
                } else {
                    break;
                }
            }
            if line[end..].starts_with('?') || line[end..].starts_with('!') {
                end += 1;
            }
            let word = &line[index..end];
            let kind = if after_def {
                Some(HlKind::Title)
            } else if matches!(word, "true" | "false" | "nil") {
                Some(HlKind::Literal)
            } else if KEYWORDS.contains(&word) {
                Some(HlKind::Keyword)
            } else if BUILTINS.contains(&word) {
                Some(HlKind::Builtin)
            } else {
                None
            };
            if let Some(kind) = kind {
                tokens.push((index..end, kind));
            }
            after_def = word == "def" || word == "class" || word == "module";
            index = end;
            continue;
        }
        if !ch.is_whitespace() {
            after_def = false;
        }
        index += ch.len_utf8();
    }
    fill_gaps(line, tokens)
}

fn highlight_line(lang: &str, line: &str) -> Vec<(Range<usize>, HlKind)> {
    let Some(kind) = hl_language(lang) else {
        return fill_gaps(line, Vec::new());
    };
    match kind {
        HlLang::Rust => scan_rust(line),
        HlLang::Python => scan_python(line),
        HlLang::Bash => scan_bash(line),
        HlLang::Js => scan_code(line, &JS_RULES),
        HlLang::Java => scan_code(line, &JAVA_RULES),
        HlLang::C => scan_code(line, &C_RULES),
        HlLang::CSharp => scan_code(line, &CSHARP_RULES),
        HlLang::Kotlin => scan_code(line, &KOTLIN_RULES),
        HlLang::Swift => scan_code(line, &SWIFT_RULES),
        HlLang::Go => scan_code(line, &GO_RULES),
        HlLang::Sql => scan_sql(line),
        HlLang::Json => scan_json(line),
        HlLang::Yaml => scan_yaml(line),
        HlLang::Css => scan_css(line),
        HlLang::Html => scan_html(line),
        HlLang::Markdown => scan_markdown(line),
        HlLang::Php => scan_php(line),
        HlLang::Ruby => scan_ruby(line),
        HlLang::Dockerfile => scan_dockerfile(line),
        HlLang::Ini => scan_ini(line),
        HlLang::Makefile => scan_makefile(line),
        HlLang::Diff => scan_diff(line),
    }
}

fn hl_color(kind: HlKind) -> Hsla {
    let dark = style::is_dark();
    let color = match kind {
        HlKind::Plain => return theme::text(),
        HlKind::Keyword => {
            if dark {
                0xff7b72
            } else {
                0xcf222e
            }
        }
        HlKind::String => {
            if dark {
                0xa5d6ff
            } else {
                0x0a3069
            }
        }
        HlKind::Comment => return theme::text_secondary(),
        HlKind::Number => {
            if dark {
                0x79c0ff
            } else {
                0x0550ae
            }
        }
        HlKind::Title => {
            if dark {
                0xd2a8ff
            } else {
                0x8250df
            }
        }
        HlKind::Builtin => {
            if dark {
                0xff7b72
            } else {
                0xcf222e
            }
        }
        HlKind::Meta => return theme::text_secondary(),
        HlKind::Attr => {
            if dark {
                0x7ee787
            } else {
                0x116329
            }
        }
        HlKind::Tag => {
            if dark {
                0x7ee787
            } else {
                0x116329
            }
        }
        HlKind::Added => {
            if dark {
                0x7ee787
            } else {
                0x116329
            }
        }
        HlKind::Deleted => {
            if dark {
                0xffa198
            } else {
                0x82071e
            }
        }
        HlKind::Literal => {
            if dark {
                0x79c0ff
            } else {
                0x0550ae
            }
        }
        HlKind::Type => {
            if dark {
                0xffa657
            } else {
                0x953800
            }
        }
    };
    gpui::rgb(color).into()
}

fn highlight_runs(lang: &str, line: &str, font: &Font) -> Vec<TextRun> {
    highlight_line(lang, line)
        .into_iter()
        .map(|(range, kind)| {
            let mut run_font = font.clone();
            if matches!(
                kind,
                HlKind::Keyword
                    | HlKind::Title
                    | HlKind::Type
                    | HlKind::Tag
                    | HlKind::Added
                    | HlKind::Deleted
            ) {
                run_font = run_font.bold();
            }
            let background_color = match kind {
                HlKind::Added => {
                    let dark = style::is_dark();
                    Some(gpui::rgb(if dark { 0x12261e } else { 0xdafbe1 }).into())
                }
                HlKind::Deleted => {
                    let dark = style::is_dark();
                    Some(gpui::rgb(if dark { 0x36151a } else { 0xffebe9 }).into())
                }
                _ => None,
            };
            TextRun {
                len: range.end - range.start,
                font: run_font,
                color: hl_color(kind),
                background_color,
                underline: None,
                strikethrough: None,
            }
        })
        .collect()
}

fn hl_css_class(kind: HlKind) -> Option<&'static str> {
    Some(match kind {
        HlKind::Plain => return None,
        HlKind::Keyword => "keyword",
        HlKind::String => "string",
        HlKind::Comment => "comment",
        HlKind::Number => "number",
        HlKind::Title => "title",
        HlKind::Builtin => "built_in",
        HlKind::Meta => "meta",
        HlKind::Attr => "attr",
        HlKind::Tag => "tag",
        HlKind::Added => "addition",
        HlKind::Deleted => "deletion",
        HlKind::Literal => "literal",
        HlKind::Type => "type",
    })
}

fn highlight_html(lang: &str, line: &str) -> String {
    let mut out = String::new();
    for (range, kind) in highlight_line(lang, line) {
        let segment = escape_html(&line[range]);
        match hl_css_class(kind) {
            Some(class) => out.push_str(&format!("<span class=\"hljs-{class}\">{segment}</span>")),
            None => out.push_str(&segment),
        }
    }
    out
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

fn markdown_token_style(kind: MdTokenKind) -> (Hsla, bool) {
    match kind {
        MdTokenKind::Plain => (theme::text(), false),
        MdTokenKind::Heading => (theme::primary(), true),
        MdTokenKind::Bold => (theme::text(), true),
        MdTokenKind::Code => (theme::success(), false),
        MdTokenKind::Link => (theme::link(), false),
    }
}

fn markdown_highlighter() -> gpui_widgets::text_area::Highlighter {
    Rc::new(|line: &str| {
        markdown_tokens(line)
            .into_iter()
            .map(|(range, kind)| {
                let (color, bold) = markdown_token_style(kind);
                gpui_widgets::text_area::CodeToken::new(range, color).bold(bold)
            })
            .collect()
    })
}

fn find_highlighter(query: String) -> gpui_widgets::text_area::Highlighter {
    Rc::new(move |line: &str| {
        let tokens = markdown_tokens(line);
        let matches = find_matches(line, &query);
        if matches.is_empty() {
            return tokens
                .into_iter()
                .map(|(range, kind)| {
                    let (color, bold) = markdown_token_style(kind);
                    gpui_widgets::text_area::CodeToken::new(range, color).bold(bold)
                })
                .collect();
        }
        let mut bounds = vec![0usize, line.len()];
        for (range, _) in &tokens {
            bounds.push(range.start);
            bounds.push(range.end);
        }
        for range in &matches {
            bounds.push(range.start);
            bounds.push(range.end);
        }
        bounds.retain(|bound| *bound <= line.len() && line.is_char_boundary(*bound));
        bounds.sort_unstable();
        bounds.dedup();
        let mut out = Vec::with_capacity(bounds.len());
        for pair in bounds.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start >= end {
                continue;
            }
            let kind = tokens
                .iter()
                .find(|(range, _)| range.start <= start && start < range.end)
                .map(|(_, kind)| *kind)
                .unwrap_or(MdTokenKind::Plain);
            let (mut color, mut bold) = markdown_token_style(kind);
            if matches
                .iter()
                .any(|range| range.start <= start && start < range.end)
            {
                color = theme::warning();
                bold = true;
            }
            out.push(gpui_widgets::text_area::CodeToken::new(start..end, color).bold(bold));
        }
        out
    })
}

impl common::ToastHost for MarkdownTool {
    fn toasts_mut(&mut self) -> &mut common::TimedToasts {
        &mut self.toasts
    }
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
        if self.find_open {
            self.find_dirty = true;
        }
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
        self.refresh_find(cx);
        if self.find_focus_pending {
            self.find_focus_pending = false;
            let handle = self.find_query.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        // 快捷键监听挂在根 div 上，而 gpui 只沿「焦点所在节点 → 祖先」这条路径派发按键。
        // 焦点不在本工具子树里时先抓过来，否则 Ctrl+O / F11 这类按键根本到不了 handle_key。
        let focus = self.focus_handle(cx);
        let editor_focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
        let find_focused = self.find_query.read(cx).focus_handle(cx).is_focused(window);
        if !focus.contains_focused(window, cx) && !editor_focused && !find_focused {
            focus.focus(window, cx);
        }
        let language = self.settings.read(cx).language;
        self.sync_editor_height(window.viewport_size().height, cx);
        let mode = self.settings.read(cx).mode;
        if mode == EditorMode::Edit || (mode == EditorMode::Split && editor_focused) {
            self.update_heading_from_caret(cx);
        }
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
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                this.handle_key(event, window, cx);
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
                    body = body.child(div().flex_1().min_w_0().child(self.render_editor_pane(cx)))
                }
                EditorMode::Preview => {
                    body = body.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.render_preview(window, cx)),
                    )
                }
                EditorMode::Split => {
                    body = body
                        .child(div().flex_1().min_w_0().child(self.render_editor_pane(cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .border_l_1()
                                .border_color(theme::border())
                                .child(self.render_preview(window, cx)),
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
            root = root.child(
                ToastStack::new(self.toasts.snapshot()).on_close(cx.listener(
                    |this, index, _, cx| {
                        this.toasts.close_at(*index);
                        cx.notify();
                    },
                )),
            );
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
