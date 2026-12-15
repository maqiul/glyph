use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, BoxShadow, Context, CursorStyle, Div, Entity, FocusHandle, Focusable,
    FontWeight, IntoElement, ParentElement, Render, Styled, Window, div, hsla, point, prelude::*,
    px,
};
use gpui_widgets::{Button, Checkbox, Modal, TextInput, theme};

use crate::{common, style};
use glyph_core::Language;
use glyph_core::Settings;
use glyph_core::i18n::tr;
use glyph_services::{ftp, sftp};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Ftp,
    Sftp,
}

/// 原版用 `window.prompt` 收新目录名 / 新名称，gpui 没有 prompt，改成工具条下方的内联输入行
#[derive(Clone, PartialEq)]
enum Prompt {
    None,
    Mkdir,
    Rename { name: String },
}

#[derive(Clone)]
struct RemoteEntry {
    name: String,
    size: u64,
    modified: String,
    is_dir: bool,
}

pub struct FtpTool {
    settings: Entity<Settings>,
    ftp: Arc<ftp::FtpSession>,
    sftp: Arc<sftp::SftpSession>,
    protocol: Protocol,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    remote_name: Entity<TextInput>,
    passive: bool,
    connected: bool,
    entries: Vec<RemoteEntry>,
    remote_path: String,
    prompt: Prompt,
    confirm_name: Option<String>,
    focus_handle: FocusHandle,
    loading: bool,
    msg: Option<String>,
}

impl FtpTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let port = cx.new(TextInput::new);
        port.update(cx, |input, cx| input.set_text_silent("21", cx));
        Self {
            settings,
            ftp: Arc::new(ftp::FtpSession::new()),
            sftp: Arc::new(sftp::SftpSession::new()),
            protocol: Protocol::Ftp,
            host: cx.new(|cx| TextInput::new(cx).placeholder("ftp.example.com")),
            port,
            username: cx.new(TextInput::new),
            password: cx.new(|cx| TextInput::new(cx).masked(true)),
            remote_name: cx.new(TextInput::new),
            passive: true,
            connected: false,
            entries: Vec::new(),
            remote_path: "/".into(),
            prompt: Prompt::None,
            confirm_name: None,
            focus_handle: cx.focus_handle(),
            loading: false,
            msg: None,
        }
    }

    /// 原版 `.ftp-msg`：成功与失败都走这一行 13px 主色文字
    fn fail(&mut self, language: Language, error: &str) {
        self.msg = Some(tr(language, "ftp.failed").replace("{e}", error));
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let host = self.host.read(cx).text().trim().to_string();
        if self.loading || host.is_empty() {
            return;
        }
        let port = self.port.read(cx).text().parse::<u16>().unwrap_or(21);
        let username = self.username.read(cx).text().to_string();
        let password = self.password.read(cx).text().to_string();
        let passive = self.passive;
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        self.loading = true;
        self.msg = None;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match protocol {
                        Protocol::Ftp => {
                            ftp::connect(&ftp, host, port, username, password, passive)
                        }
                        Protocol::Sftp => sftp::connect(&sftp, host, port, username, password),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(()) => {
                        this.connected = true;
                        this.list_at("/".into(), cx);
                    }
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        this.fail(language, &error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        // 两种协议的会话都要关，否则切到另一边时旧连接还挂着
        ftp::disconnect(&self.ftp);
        sftp::disconnect(&self.sftp);
        self.connected = false;
        self.entries.clear();
        self.prompt = Prompt::None;
        self.confirm_name = None;
        self.msg = None;
        cx.notify();
    }

    /// 列目录成功才落地 `remote_path`，和原版 `doList` 里「invoke 之后才改 cwd」一致
    fn list_at(&mut self, path: String, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let entries = match protocol {
                        Protocol::Ftp => ftp::list(&ftp, path.clone())?
                            .into_iter()
                            .map(|entry| RemoteEntry {
                                name: entry.name,
                                size: entry.size,
                                modified: entry.modified,
                                is_dir: entry.is_dir,
                            })
                            .collect(),
                        Protocol::Sftp => sftp::list(&sftp, path.clone())?
                            .into_iter()
                            .map(|entry| RemoteEntry {
                                name: entry.name,
                                size: entry.size,
                                modified: format_mtime(entry.mtime),
                                is_dir: entry.is_dir,
                            })
                            .collect(),
                    };
                    Ok::<(String, Vec<RemoteEntry>), glyph_services::error::GlyphError>((
                        path, entries,
                    ))
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((path, entries)) => {
                        this.remote_path = path;
                        this.entries = entries;
                    }
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        this.fail(language, &error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn enter(&mut self, name: &str, cx: &mut Context<Self>) {
        let path = join_remote(&self.remote_path, name);
        self.list_at(path, cx);
    }

    fn go_parent(&mut self, cx: &mut Context<Self>) {
        if self.remote_path != "/" {
            let path = parent_remote(&self.remote_path).to_string();
            self.list_at(path, cx);
        }
    }

    fn transfer(&mut self, upload: bool, name: String, local: PathBuf, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        let remote = join_remote(&self.remote_path, &name);
        let base = self.remote_path.clone();
        let local_task = local.clone();
        self.loading = true;
        self.msg = None;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match (protocol, upload) {
                        (Protocol::Ftp, true) => ftp::upload(
                            &ftp,
                            local_task.to_string_lossy().to_string(),
                            remote.clone(),
                        ),
                        (Protocol::Ftp, false) => {
                            ftp::download(&ftp, remote, local_task.to_string_lossy().to_string())
                        }
                        (Protocol::Sftp, true) => sftp::upload(
                            &sftp,
                            local_task.to_string_lossy().to_string(),
                            remote.clone(),
                        ),
                        (Protocol::Sftp, false) => {
                            sftp::download(&sftp, remote, local_task.to_string_lossy().to_string())
                        }
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                let language = this.settings.read(cx).language;
                match result {
                    Ok(()) => {
                        if upload {
                            // 原版上传完重新列目录，下载只报落地路径
                            this.list_at(base, cx);
                            this.msg = Some(tr(language, "ftp.uploaded").replace("{n}", &name));
                        } else {
                            this.msg = Some(
                                tr(language, "ftp.done")
                                    .replace("{p}", &local.display().to_string()),
                            );
                        }
                    }
                    Err(error) => this.fail(language, &error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 下载一律先问保存位置，和原版的 save 对话框一致，不再静默丢进下载目录
    fn download(&mut self, entry: RemoteEntry, cx: &mut Context<Self>) {
        if entry.is_dir || self.loading {
            return;
        }
        let name = entry.name.clone();
        let dialog_name = name.clone();
        cx.spawn(async move |entity, cx| {
            let path = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_file_name(&dialog_name)
                        .save_file()
                })
                .await;
            if let Some(path) = path {
                let _ = entity.update(cx, |this, cx| {
                    this.transfer(false, name, path, cx);
                });
            }
        })
        .detach();
    }

    fn upload_picked(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let name = name.to_string();
        self.transfer(true, name, path, cx);
    }

    /// 对应原版 `newFolder()`：prompt 的第二个参数是默认值
    fn new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = Prompt::Mkdir;
        self.confirm_name = None;
        self.remote_name
            .update(cx, |input, cx| input.set_text_silent("new-folder", cx));
        let handle = self.remote_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn start_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = Prompt::Rename { name: name.clone() };
        self.confirm_name = None;
        self.remote_name
            .update(cx, |input, cx| input.set_text_silent(name, cx));
        let handle = self.remote_name.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        self.prompt = Prompt::None;
        cx.notify();
    }

    fn submit_prompt(&mut self, cx: &mut Context<Self>) {
        match self.prompt.clone() {
            Prompt::None => {}
            Prompt::Mkdir => self.mkdir(cx),
            Prompt::Rename { name } => self.rename(name, cx),
        }
    }

    fn rename(&mut self, old_name: String, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let new_name = self.remote_name.read(cx).text().trim().to_string();
        if new_name.is_empty() || new_name == old_name {
            self.prompt = Prompt::None;
            cx.notify();
            return;
        }
        let base = self.remote_path.clone();
        let from = join_remote(&base, &old_name);
        let to = join_remote(&base, &new_name);
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match protocol {
                        Protocol::Ftp => ftp::rename(&ftp, from, to),
                        Protocol::Sftp => sftp::rename(&sftp, from, to),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(()) => {
                        this.prompt = Prompt::None;
                        this.list_at(base, cx);
                    }
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        this.fail(language, &error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, name: String, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.confirm_name = None;
        let base = self.remote_path.clone();
        let remote = join_remote(&base, &name);
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match protocol {
                        Protocol::Ftp => ftp::delete(&ftp, remote),
                        Protocol::Sftp => sftp::delete(&sftp, remote),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(()) => this.list_at(base, cx),
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        this.fail(language, &error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mkdir(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let name = self.remote_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let base = self.remote_path.clone();
        let remote = join_remote(&base, &name);
        let protocol = self.protocol;
        let ftp = self.ftp.clone();
        let sftp = self.sftp.clone();
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match protocol {
                        Protocol::Ftp => ftp::mkdir(&ftp, remote),
                        Protocol::Sftp => sftp::mkdir(&sftp, remote),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(()) => {
                        this.prompt = Prompt::None;
                        this.list_at(base, cx);
                    }
                    Err(error) => {
                        let language = this.settings.read(cx).language;
                        this.fail(language, &error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 原版 `.ftp-field`：12px 灰字标题 + 5px 间距 + 控件
    fn field(label: String, control: impl IntoElement) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            .text_size(px(12.))
            .text_color(theme::text_secondary())
            .child(label)
            .child(control)
    }

    /// 原版 `.ftp-connect` 里的 `.ftp-card`：400px 居中卡片
    fn render_connect(&self, language: Language, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let host_empty = self.host.read(cx).text().trim().is_empty();
        let msg = self.msg.clone();
        div()
            .flex()
            .justify_center()
            .px(px(20.))
            .py(px(40.))
            .child(
                div()
                    .w(px(400.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(28.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(theme::border())
                    .bg(crate::style::surface())
                    .shadow(vec![BoxShadow {
                        color: hsla(0., 0., 0., 0.08),
                        offset: point(px(0.), px(8.)),
                        blur_radius: px(30.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD)
                            .line_height(px(28.))
                            .child(tr(language, "ftp.title")),
                    )
                    .child(Self::field(
                        tr(language, "ftp.protocol"),
                        common::seg(
                            "ftp-proto",
                            ["FTP", "SFTP"],
                            if self.protocol == Protocol::Ftp { 0 } else { 1 },
                            common::SegStyle::full_row(),
                            cx.listener(|this, index, _, cx| {
                                if this.connected {
                                    return;
                                }
                                let next = if *index == 0 {
                                    Protocol::Ftp
                                } else {
                                    Protocol::Sftp
                                };
                                if next != this.protocol {
                                    this.protocol = next;
                                    // 原版不动端口，但 SFTP 停在 21 上必然连不上，只在没改过时代填
                                    let current = this.port.read(cx).text().trim().to_string();
                                    if current == "21" || current == "22" {
                                        let port = if next == Protocol::Ftp { "21" } else { "22" };
                                        this.port.update(cx, |input, cx| {
                                            input.set_text_silent(port, cx)
                                        });
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    ))
                    .child(Self::field(tr(language, "ftp.host"), self.host.clone()))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(14.))
                            .child(
                                Self::field(tr(language, "ftp.port"), self.port.clone()).flex_1(),
                            )
                            .when(self.protocol == Protocol::Ftp, |row| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .pb(px(10.))
                                        .whitespace_nowrap()
                                        .text_size(px(12.))
                                        .text_color(theme::text_secondary())
                                        .child(
                                            Checkbox::new(
                                                tr(language, "ftp.passive"),
                                                self.passive,
                                            )
                                            .on_change(cx.listener(|this, value, _, cx| {
                                                this.passive = *value;
                                                cx.notify();
                                            }))
                                            .when(busy, |check| check.disabled(true)),
                                        ),
                                )
                            }),
                    )
                    .child(Self::field(tr(language, "ftp.user"), self.username.clone()))
                    .child(Self::field(tr(language, "ftp.pass"), self.password.clone()))
                    .child(
                        div()
                            .pt(px(4.))
                            // 原版 `.btn:disabled` 只是整颗按钮 45% 透明度，控件库会换成白底灰字，
                            // 所以这里保留实心按钮，用外层透明度复刻禁用态
                            .when(busy || host_empty, |cta| cta.opacity(0.45))
                            .child(
                                Button::new(if busy {
                                    tr(language, "ftp.connecting")
                                } else {
                                    tr(language, "ftp.connect")
                                })
                                .primary()
                                .block()
                                .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                            ),
                    )
                    .when_some(msg, |card, msg| {
                        card.child(
                            div()
                                .text_size(px(13.))
                                .text_color(theme::primary())
                                .child(format!("⚠ {msg}")),
                        )
                    })
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::text_secondary())
                            .child(tr(language, "ftp.note")),
                    ),
            )
            .into_any_element()
    }

    /// 原版 `.ftp-bar` + `.ftp-msg` + `.ftp-list`
    fn render_browse(&self, language: Language, busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut out = div().flex().flex_col();
        out = out.child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.))
                .mb(px(12.))
                .child(
                    Button::new(format!("↑ {}", tr(language, "ftp.parent")))
                        .secondary()
                        .disabled(busy || self.remote_path == "/")
                        .on_click(cx.listener(|this, _, _, cx| this.go_parent(cx))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::border())
                        .bg(crate::style::surface())
                        .font_family(style::MONO)
                        .text_size(px(13.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(self.remote_path.clone()),
                )
                .child(
                    Button::new(tr(language, "ftp.refresh"))
                        .secondary()
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let path = this.remote_path.clone();
                            this.list_at(path, cx);
                        })),
                )
                .child(
                    Button::new(tr(language, "ftp.mkdir"))
                        .secondary()
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.new_folder(window, cx))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .when(busy, |cta| cta.opacity(0.45))
                        .child(Button::new(tr(language, "ftp.upload")).primary().on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.loading {
                                    return;
                                }
                                cx.spawn(async move |entity, cx| {
                                    let path = cx
                                        .background_executor()
                                        .spawn(async move { rfd::FileDialog::new().pick_file() })
                                        .await;
                                    if let Some(path) = path {
                                        let _ = entity
                                            .update(cx, |this, cx| this.upload_picked(path, cx));
                                    }
                                })
                                .detach();
                            }),
                        )),
                )
                .child(
                    Button::new(tr(language, "ftp.disconnect"))
                        .secondary()
                        .on_click(cx.listener(|this, _, _, cx| this.disconnect(cx))),
                ),
        );

        if let Some(msg) = &self.msg {
            out = out.child(
                div()
                    .text_size(px(13.))
                    .mb(px(10.))
                    .text_color(theme::primary())
                    .child(msg.clone()),
            );
        }

        if self.prompt != Prompt::None {
            let renaming = matches!(self.prompt, Prompt::Rename { .. });
            out = out.child(
                div()
                    .id("ftp-prompt")
                    // 原版是原生 `prompt()`：回车提交、Esc 取消
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                        match event.keystroke.key.as_str() {
                            "enter" => this.submit_prompt(cx),
                            "escape" => this.cancel_prompt(cx),
                            _ => {}
                        }
                    }))
                    .flex()
                    .items_end()
                    .gap(px(14.))
                    .mb(px(12.))
                    .child(
                        Self::field(
                            tr(
                                language,
                                if renaming {
                                    "ftp.renamePrompt"
                                } else {
                                    "ftp.mkdirPrompt"
                                },
                            ),
                            self.remote_name.clone(),
                        )
                        .flex_1(),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .when(busy, |cta| cta.opacity(0.45))
                            .child(
                                Button::new(tr(
                                    language,
                                    if renaming { "ftp.rename" } else { "ftp.mkdir" },
                                ))
                                .primary()
                                .on_click(cx.listener(|this, _, _, cx| this.submit_prompt(cx))),
                            ),
                    )
                    .child(
                        Button::new(tr(language, "common.cancel"))
                            .secondary()
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_prompt(cx))),
                    ),
            );
        }

        out = out.child(self.render_table(language, busy, cx));
        out.into_any_element()
    }

    fn render_table(&self, language: Language, busy: bool, cx: &mut Context<Self>) -> Div {
        let mut table = div().flex().flex_col();
        table = table.child(
            div()
                .flex()
                .child(th(tr(language, "ftp.name")).flex_1().min_w_0())
                .child(th(tr(language, "ftp.size")).w(px(110.)).justify_end())
                .child(th(tr(language, "ftp.modified")).w(px(180.)))
                .child(cell().w(px(200.)).justify_end()),
        );
        if self.entries.is_empty() && !busy {
            table = table.child(
                cell()
                    .w_full()
                    .justify_center()
                    .py(px(24.))
                    .text_color(theme::text_secondary())
                    .child(tr(language, "ftp.empty")),
            );
        }
        for (index, entry) in self.entries.iter().enumerate() {
            let name = entry.name.clone();
            let icon = if entry.is_dir { "📁" } else { "📄" };
            let size = if entry.is_dir {
                "—".to_string()
            } else {
                fmt_size(entry.size)
            };
            let modified = entry.modified.clone();
            let delete_target = name.clone();
            let rename_target = name.clone();
            let download_entry = entry.clone();
            table = table.child(
                div()
                    .id(("ftp-row", index))
                    .flex()
                    .cursor(CursorStyle::Arrow)
                    .hover(|row| row.bg(crate::style::surface()))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        // 原版 `@dblclick="enter(e)"`，文件行点了不响应
                        if event.click_count() >= 2
                            && !this.loading
                            && let Some(entry) = this.entries.get(index)
                            && entry.is_dir
                        {
                            let name = entry.name.clone();
                            this.enter(&name, cx);
                        }
                    }))
                    .child(
                        cell()
                            .flex_1()
                            .min_w_0()
                            .font_family(style::MONO)
                            .child(format!("{icon} {name}")),
                    )
                    .child(
                        cell()
                            .w(px(110.))
                            .justify_end()
                            .font_family(style::MONO)
                            .child(size),
                    )
                    .child(
                        cell()
                            .w(px(180.))
                            .text_color(theme::text_secondary())
                            .child(modified),
                    )
                    .child(
                        cell()
                            .w(px(200.))
                            .justify_end()
                            .gap(px(4.))
                            .when(!entry.is_dir, |actions| {
                                actions.child(
                                    Button::new(tr(language, "ftp.download"))
                                        .secondary()
                                        .small()
                                        .disabled(busy)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.download(download_entry.clone(), cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new(tr(language, "ftp.rename"))
                                    .secondary()
                                    .small()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.start_rename(rename_target.clone(), window, cx);
                                    })),
                            )
                            .child(
                                Button::new(tr(language, "ftp.delete"))
                                    .danger()
                                    .small()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.confirm_name = Some(delete_target.clone());
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        table
    }
}

/// 原版 `.ftp-list td`：`padding:8px 10px` + `border-bottom`，靠整行拉伸对齐分隔线
fn cell() -> Div {
    div()
        .flex()
        .items_center()
        .px(px(10.))
        .py(px(8.))
        .border_b_1()
        .border_color(theme::border())
        .text_size(px(13.))
}

/// 原版 `.ftp-list th`：12px / 500 / 次要文字色
fn th(label: String) -> Div {
    cell()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_secondary())
        .child(label)
}

/// 原版 `fmtSize`：只有 B / KB / MB 三档，KB 与 MB 保留 1 位小数
fn fmt_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1_048_576 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    }
}

fn format_mtime(seconds: u64) -> String {
    if seconds == 0 {
        return String::new();
    }
    chrono::DateTime::<chrono::Utc>::from_timestamp(seconds as i64, 0)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%Y/%m/%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

impl Focusable for FtpTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FtpTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let busy = self.loading;
        let content = if self.connected {
            self.render_browse(language, busy, cx)
        } else {
            self.render_connect(language, busy, cx)
        };
        let mut root = div()
            .id("ftp-tool")
            .size_full()
            .overflow_y_scroll()
            .px(px(28.))
            .py(px(24.))
            .bg(theme::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .child(content);
        // 原版是 `window.confirm`：居中的模态比锚在最后一列的浮层更贴近，也不会被窗口右缘裁掉
        if let Some(name) = self.confirm_name.clone() {
            let dismiss = cx.listener(|this, _, _, cx| {
                this.confirm_name = None;
                cx.notify();
            });
            let confirm = cx.listener(|this, _, _, cx| {
                let Some(name) = this.confirm_name.take() else {
                    return;
                };
                this.delete(name, cx);
            });
            let close = {
                let entity = cx.entity();
                move |_: &mut Window, cx: &mut App| {
                    entity.update(cx, |this, cx| {
                        this.confirm_name = None;
                        cx.notify();
                    });
                }
            };
            root = root.child(
                Modal::new(tr(language, "ftp.delete"))
                    .width(px(420.))
                    .on_close(close)
                    .child(tr(language, "ftp.confirmDelete").replace("{n}", &name))
                    .footer(
                        div()
                            .flex()
                            .gap(px(8.))
                            .justify_end()
                            .child(
                                Button::new(tr(language, "common.cancel"))
                                    .secondary()
                                    .on_click(dismiss),
                            )
                            .child(
                                Button::new(tr(language, "ftp.delete"))
                                    .danger()
                                    .on_click(confirm),
                            ),
                    ),
            );
        }
        root
    }
}

fn join_remote(base: &str, name: &str) -> String {
    if base == "/" {
        format!("/{}", name.trim_start_matches('/'))
    } else {
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            name.trim_start_matches('/')
        )
    }
}

fn parent_remote(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed
        .rsplit_once('/')
        .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
        .unwrap_or("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_paths_join_without_duplicate_slashes() {
        assert_eq!(join_remote("/", "a"), "/a");
        assert_eq!(join_remote("/data", "/a.txt"), "/data/a.txt");
        assert_eq!(join_remote("/data/", "a.txt"), "/data/a.txt");
    }

    #[test]
    fn parent_walks_up_to_root() {
        assert_eq!(parent_remote("/data/sub"), "/data");
        assert_eq!(parent_remote("/data"), "/");
        assert_eq!(parent_remote("/"), "/");
    }

    #[test]
    fn sizes_use_the_original_three_buckets() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(512), "512 B");
        assert_eq!(fmt_size(1023), "1023 B");
        assert_eq!(fmt_size(1024), "1.0 KB");
        assert_eq!(fmt_size(1536), "1.5 KB");
        assert_eq!(fmt_size(1_048_575), "1024.0 KB");
        assert_eq!(fmt_size(1_048_576), "1.0 MB");
        assert_eq!(fmt_size(1_500_000), "1.4 MB");
        assert_eq!(fmt_size(20 * 1_048_576), "20.0 MB");
    }

    #[test]
    fn mtime_formats_as_local_datetime() {
        assert_eq!(format_mtime(0), "");
        assert_eq!(format_mtime(1_700_000_000).len(), 19);
    }
}
