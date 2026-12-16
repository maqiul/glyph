use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AnyWindowHandle, Context, CursorStyle, ElementId, Entity, ExternalPaths,
    FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    ParentElement, Render, Styled, Subscription, Window, div, prelude::*, px,
};
use gpui_widgets::{
    Button, CommandPalette, PaletteItem, ToastItem, ToastStack, command_palette, theme,
};

use crate::{
    DevTool, FileTool, FtpTool, ImageTool, MarkdownTool, OcrTool, PdfTool, ScreenshotTool, common,
    style,
};
use glyph_core::i18n::tr;
use glyph_core::{Language, Settings, Theme, ToolId};
use glyph_platform::system::{self, SystemEvent, SystemServices};

gpui::actions!(
    glyph,
    [
        TogglePalette,
        ToggleTheme,
        NewMarkdown,
        OpenMarkdown,
        SaveMarkdown
    ]
);

pub struct GlyphApp {
    settings: Entity<Settings>,
    markdown: Entity<MarkdownTool>,
    screenshot: Entity<ScreenshotTool>,
    ocr: Entity<OcrTool>,
    dev: Entity<DevTool>,
    pdf: Entity<PdfTool>,
    file: Entity<FileTool>,
    image: Entity<ImageTool>,
    ftp: Entity<FtpTool>,
    palette: Entity<CommandPalette>,
    focus_handle: FocusHandle,
    settings_open: bool,
    main_window: AnyWindowHandle,
    _system: Option<SystemServices>,
    _settings_subscription: Subscription,
    checking_update: bool,
    update_available: bool,
    update_status: Option<String>,
    toasts: common::TimedToasts,
}

impl GlyphApp {
    fn new(
        settings: Entity<Settings>,
        main_window: AnyWindowHandle,
        system: Option<SystemServices>,
        events: Option<flume::Receiver<SystemEvent>>,
        initial_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let markdown = cx.new(|cx| MarkdownTool::new(settings.clone(), cx));
        let screenshot = cx.new(|cx| ScreenshotTool::new(settings.clone(), main_window, cx));
        let ocr = cx.new(|cx| OcrTool::new(settings.clone(), cx));
        let dev = cx.new(|cx| DevTool::new(settings.clone(), cx));
        let pdf = cx.new(|cx| PdfTool::new(settings.clone(), cx));
        let file = cx.new(|cx| FileTool::new(settings.clone(), cx));
        let image = cx.new(|cx| ImageTool::new(settings.clone(), cx));
        let ftp = cx.new(|cx| FtpTool::new(settings.clone(), cx));
        let app = cx.entity();
        let palette = cx.new(|cx| {
            CommandPalette::new(cx, palette_items()).on_select(move |label, window, cx| {
                app.update(cx, |this, cx| this.execute_command(label, window, cx));
            })
        });
        let subscription = cx.observe(&settings, |this, _, cx| {
            let snapshot = this.settings.read(cx).clone();
            let sequence = glyph_core::settings::next_save_sequence();
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = snapshot.save_ordered(sequence) {
                        eprintln!("settings save failed: {error}");
                    }
                })
                .detach();
        });
        if let Some(events) = events {
            cx.spawn(async move |entity, cx| {
                while let Ok(event) = events.recv_async().await {
                    let _ = entity.update(cx, |this, cx| this.on_system_event(event, cx));
                }
            })
            .detach();
        }
        let mut app = Self {
            settings,
            markdown,
            screenshot,
            ocr,
            dev,
            pdf,
            file,
            image,
            ftp,
            palette,
            focus_handle: cx.focus_handle(),
            settings_open: false,
            main_window,
            _system: system,
            _settings_subscription: subscription,
            checking_update: false,
            update_available: false,
            update_status: None,
            toasts: common::TimedToasts::new(),
        };
        if let Some(path) = initial_path {
            app.route_path(&path, cx);
        }
        app
    }

    fn on_system_event(&mut self, event: SystemEvent, cx: &mut Context<Self>) {
        match event {
            SystemEvent::Show => self.raise_main_window(cx),
            SystemEvent::OpenFile(path) => {
                self.raise_main_window(cx);
                if let Some(path) = path {
                    self.route_path(&path, cx);
                }
            }
            SystemEvent::Quit => cx.quit(),
            SystemEvent::Screenshot => {
                self.settings.update(cx, |settings, cx| {
                    settings.active_tool = ToolId::Screenshot;
                    settings.pending_capture = true;
                    cx.notify();
                });
                let handle = self.main_window;
                let screenshot = self.screenshot.clone();
                let _ = handle.update(cx, |_, window, cx| {
                    window.activate_window();
                    screenshot.update(cx, |screenshot, cx| screenshot.region_capture(window, cx));
                });
            }
        }
        cx.notify();
    }

    /// 把主窗口从托盘隐藏状态显示回前台并聚焦（托盘显示、全局快捷键、二次启动共用）。
    fn raise_main_window(&mut self, cx: &mut Context<Self>) {
        let handle = self.main_window;
        let hwnd = handle
            .update(cx, |_, window, _| native_window_handle(window))
            .ok()
            .flatten();
        if let Some(hwnd) = hwnd {
            system::set_window_visible(hwnd, true);
        }
        cx.activate(true);
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        cx.refresh_windows();
    }

    fn select_tool(&mut self, tool: ToolId, cx: &mut Context<Self>) {
        self.settings.update(cx, |settings, cx| {
            settings.active_tool = tool;
            cx.notify();
        });
        self.settings_open = false;
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let theme = match self.settings.read(cx).theme {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Light,
        };
        self.settings.update(cx, |settings, cx| {
            settings.theme = theme;
            cx.notify();
        });
        apply_theme(theme, cx);
        self.refresh_tools(cx);
    }

    fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.settings.update(cx, |settings, cx| {
            settings.language = language;
            cx.notify();
        });
        self.refresh_tools(cx);
    }

    fn refresh_tools(&mut self, cx: &mut Context<Self>) {
        self.markdown.update(cx, |_, cx| cx.notify());
        self.screenshot.update(cx, |_, cx| cx.notify());
        self.ocr.update(cx, |_, cx| cx.notify());
        self.dev.update(cx, |_, cx| cx.notify());
        self.pdf.update(cx, |_, cx| cx.notify());
        self.file.update(cx, |_, cx| cx.notify());
        self.image.update(cx, |_, cx| cx.notify());
        self.ftp.update(cx, |_, cx| cx.notify());
        cx.refresh_windows();
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette
            .update(cx, |palette, cx| palette.open(window, cx));
    }

    fn open_markdown_dialog(&mut self, cx: &mut Context<Self>) {
        self.markdown
            .update(cx, |markdown, cx| markdown.open_dialog(cx));
    }

    fn execute_command(
        &mut self,
        label: &gpui::SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let language = self.settings.read(cx).language;
        if let Some(tool) = ToolId::ALL
            .into_iter()
            .find(|tool| tr(language, &format!("tools.{}", tool.key())) == label.as_ref())
        {
            self.select_tool(tool, cx);
        } else if label.as_ref() == tr(language, "command.theme") {
            self.toggle_theme(cx);
        } else if label.as_ref() == tr(language, "command.settings") {
            self.settings_open = true;
            cx.notify();
        } else if label.as_ref() == tr(language, "command.new") {
            self.select_tool(ToolId::Markdown, cx);
            self.markdown
                .update(cx, |markdown, cx| markdown.new_file(cx));
        } else if label.as_ref() == tr(language, "command.open") {
            self.select_tool(ToolId::Markdown, cx);
            self.open_markdown_dialog(cx);
        } else if label.as_ref() == tr(language, "command.save") {
            self.markdown.update(cx, |markdown, cx| markdown.save(cx));
        }
        let _ = window;
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if self.checking_update {
            return;
        }
        let language = self.settings.read(cx).language;
        self.checking_update = true;
        self.update_status = Some(tr(language, "settings.checking"));
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { system::check_for_update() })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.checking_update = false;
                match result {
                    Ok(Some(version)) => {
                        this.update_available = true;
                        this.update_status = Some(format!("v{version}"));
                    }
                    Ok(None) => {
                        this.update_available = false;
                        this.update_status =
                            Some(tr(this.settings.read(cx).language, "settings.upToDate"));
                    }
                    Err(error) => {
                        this.update_status = Some(format!(
                            "{}: {error}",
                            tr(this.settings.read(cx).language, "settings.updateFailed")
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        self.checking_update = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { system::install_update() })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.checking_update = false;
                if let Err(error) = result {
                    this.update_status = Some(error.to_string());
                    common::push_toast(this, cx, ToastItem::new(error.to_string()).danger());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_toggle_palette(
        &mut self,
        _: &TogglePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(window, cx);
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(cx);
    }

    fn on_new_markdown(&mut self, _: &NewMarkdown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(ToolId::Markdown, cx);
        self.markdown
            .update(cx, |markdown, cx| markdown.new_file(cx));
    }

    fn on_open_markdown(&mut self, _: &OpenMarkdown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(ToolId::Markdown, cx);
        self.open_markdown_dialog(cx);
    }

    fn on_save_markdown(&mut self, _: &SaveMarkdown, _: &mut Window, cx: &mut Context<Self>) {
        self.markdown.update(cx, |markdown, cx| markdown.save(cx));
    }

    fn render_activity_bar(
        &mut self,
        cx: &mut Context<Self>,
        height: gpui::Pixels,
    ) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let active = self.settings.read(cx).active_tool;
        let expanded = self.settings.read(cx).sidebar_expanded;
        let mut list = div()
            .id("activity-list")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .overflow_y_scroll();
        for tool in ToolId::ALL {
            let label = tr(language, &format!("tools.{}", tool.key()));
            let selected = tool == active;
            let color = if selected {
                theme::primary()
            } else {
                theme::text_secondary()
            };
            let mut row = div()
                .id(ElementId::Name(format!("tool-{}", tool.key()).into()))
                .relative()
                .h(px(38.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .cursor(CursorStyle::PointingHand)
                .text_color(if selected {
                    theme::primary()
                } else {
                    theme::text_secondary()
                })
                .child(common::line_icon(tool.icon_path(), 20., color));
            // 收起态照抄 `.activity-bar`：48px 轨道里居中放 38×38 的图标按钮
            row = if expanded {
                row.w_full().px(px(8.))
            } else {
                row.w(px(38.)).self_center().justify_center()
            };
            if selected {
                row = row.bg(theme::fill_secondary());
            } else {
                row = row.hover(|style| {
                    style
                        .bg(theme::control_item_bg_hover())
                        .text_color(theme::text())
                });
            }
            row = row.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.select_tool(tool, cx)),
            );
            if expanded {
                row = row.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(label),
                );
            }
            if selected {
                row = row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(8.))
                        .bottom(px(8.))
                        .w(px(3.))
                        .rounded_r(px(2.))
                        .bg(theme::primary()),
                );
            }
            list = list.child(row);
        }
        let toggle_path = if expanded {
            "M4 5h16v14H4z M9 5v14 M14.5 10l-2 2 2 2"
        } else {
            "M4 5h16v14H4z M9 5v14 M11.5 10l2 2-2 2"
        };
        let toggle_label = tr(
            language,
            if expanded {
                "nav.collapse"
            } else {
                "nav.expand"
            },
        );
        let mut toggle = div()
            .id("nav-toggle")
            .relative()
            .h(px(38.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .cursor(CursorStyle::PointingHand)
            .text_color(theme::text_secondary())
            .hover(|style| {
                style
                    .bg(theme::control_item_bg_hover())
                    .text_color(theme::text())
            })
            .child(common::line_icon(toggle_path, 20., theme::text_secondary()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    let expanded = !this.settings.read(cx).sidebar_expanded;
                    this.settings.update(cx, |settings, cx| {
                        settings.sidebar_expanded = expanded;
                        cx.notify();
                    });
                }),
            );
        if expanded {
            toggle = toggle.w_full().px(px(10.)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.5))
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(toggle_label),
            );
        } else {
            toggle = toggle.w(px(38.)).self_center().justify_center();
        }
        div()
            .w(if expanded { px(136.) } else { px(48.) })
            .h(height)
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(theme::border())
            .bg(style::surface())
            .child(list)
            .child(
                div()
                    .flex_shrink_0()
                    .p_2()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(toggle),
            )
    }

    fn render_tool(&mut self, cx: &mut Context<Self>) -> AnyElement {
        match self.settings.read(cx).active_tool {
            ToolId::Markdown => self.markdown.clone().into_any_element(),
            ToolId::Screenshot => self.screenshot.clone().into_any_element(),
            ToolId::Ocr => self.ocr.clone().into_any_element(),
            ToolId::Dev => self.dev.clone().into_any_element(),
            ToolId::Pdf => self.pdf.clone().into_any_element(),
            ToolId::File => self.file.clone().into_any_element(),
            ToolId::Image => self.image.clone().into_any_element(),
            ToolId::Ftp => self.ftp.clone().into_any_element(),
        }
    }

    fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let language = self.settings.read(cx).language;
        let theme_value = self.settings.read(cx).theme;
        let mut panel = div()
            .absolute()
            .top(px(42.))
            .right(px(96.))
            .w(px(300.))
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::bg_elevated())
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .child(common_field(tr(language, "settings.language")))
            .child(
                // 原版 `.setting-row`：等宽独立按钮，选中态实色主色
                common::seg(
                    "setting-lang",
                    ["中文", "English"],
                    if language == Language::Zh { 0 } else { 1 },
                    common::SegStyle::row(),
                    cx.listener(|this, index, _, cx| {
                        this.set_language(
                            if *index == 0 {
                                Language::Zh
                            } else {
                                Language::En
                            },
                            cx,
                        )
                    }),
                ),
            )
            .child(common_field(tr(language, "settings.theme")))
            .child(common::seg(
                "setting-theme",
                ["☀️ Light", "🌙 Dark"],
                if theme_value == Theme::Light { 0 } else { 1 },
                common::SegStyle::row(),
                cx.listener(|this, index, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.theme = if *index == 0 {
                            Theme::Light
                        } else {
                            Theme::Dark
                        };
                        cx.notify();
                    });
                    apply_theme(
                        if *index == 0 {
                            Theme::Light
                        } else {
                            Theme::Dark
                        },
                        cx,
                    );
                    this.refresh_tools(cx);
                }),
            ))
            .child(common_field(tr(language, "settings.update")));
        if self.update_available {
            panel = panel.child(
                Button::new("Install update")
                    .primary()
                    .loading(self.checking_update)
                    .on_click(cx.listener(|this, _, _, cx| this.install_update(cx))),
            );
        } else {
            panel = panel.child(
                Button::new(tr(language, "settings.checkUpdate"))
                    .secondary()
                    .loading(self.checking_update)
                    .on_click(cx.listener(|this, _, _, cx| this.check_update(cx))),
            );
        }
        if let Some(status) = &self.update_status {
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(status.clone()),
            );
        }
        panel = panel.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(theme::text_secondary())
                .child(format!(
                    "Glyph v{} · GPUI · {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS
                )),
        );
        panel.into_any_element()
    }

    /// 原版每个面板各自监听 `app-file-drop`，只认自己那类文件且不切页，
    /// 所以拖拽按当前激活面板分流；换页的扩展名路由只留给文件关联启动
    fn on_drop(&mut self, paths: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first() else {
            return;
        };
        let path = path.to_path_buf();
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let image = common::is_image_ext(&extension);
        match self.settings.read(cx).active_tool {
            ToolId::Ocr if image => {
                self.ocr.update(cx, |ocr, cx| ocr.drop_path(path, cx));
            }
            ToolId::Image if image => {
                self.image
                    .update(cx, |image, cx| image.select_path(path, cx));
            }
            ToolId::Markdown => {
                self.markdown
                    .update(cx, |markdown, cx| markdown.open_path(path, cx));
            }
            ToolId::Pdf => {
                self.pdf.update(cx, |pdf, cx| pdf.drop_path(path, cx));
            }
            ToolId::File => {
                self.file.update(cx, |file, cx| file.select_path(path, cx));
            }
            ToolId::Dev if image => {
                self.dev.update(cx, |dev, cx| dev.drop_path(path, cx));
            }
            _ => {}
        }
    }

    /// 文件关联启动：按扩展名挑一个面板，再把文件直接塞进去
    fn route_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let path = path.to_path_buf();
        match extension.as_str() {
            "md" | "markdown" | "mdown" | "mkd" | "mkdn" => {
                self.select_tool(ToolId::Markdown, cx);
                self.markdown
                    .update(cx, |markdown, cx| markdown.open_path(path, cx));
            }
            "pdf" => {
                self.select_tool(ToolId::Pdf, cx);
                self.pdf.update(cx, |pdf, cx| pdf.set_paths(vec![path], cx));
            }
            ext if common::is_image_ext(ext) => {
                self.select_tool(ToolId::Image, cx);
                self.image
                    .update(cx, |image, cx| image.select_path(path, cx));
            }
            _ => {
                self.select_tool(ToolId::File, cx);
                self.file.update(cx, |file, cx| file.select_path(path, cx));
            }
        }
    }
}

impl Focusable for GlyphApp {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl common::ToastHost for GlyphApp {
    fn toasts_mut(&mut self) -> &mut common::TimedToasts {
        &mut self.toasts
    }
}

impl Render for GlyphApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let active = self.settings.read(cx).active_tool;
        let viewport = window.viewport_size();
        let body_height = viewport.height - px(38.);
        let title = tr(language, &format!("tools.{}", active.key()));
        let theme_button = div()
            .id("titlebar-theme")
            .w(px(30.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor(CursorStyle::PointingHand)
            .text_color(theme::text_secondary())
            .hover(|style| {
                style
                    .bg(theme::control_item_bg_hover())
                    .text_color(theme::text())
            })
            .child(common::line_icon(
                "M12 3a9 9 0 1 0 9 9c0-.5 0-1-.1-1.5A7 7 0 0 1 12 3z",
                17.,
                theme::text_secondary(),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_theme(cx)),
            );
        let settings_button = div()
            .id("titlebar-settings")
            .w(px(30.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor(CursorStyle::PointingHand)
            .text_color(theme::text_secondary())
            .hover(|style| {
                style
                    .bg(theme::control_item_bg_hover())
                    .text_color(theme::text())
            })
            .child(common::line_icon(
                "M4 7h10M18 7h2M4 17h2M10 17h10M14 4v6M8 14v6",
                17.,
                theme::text_secondary(),
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.settings_open = !this.settings_open;
                    cx.notify();
                }),
            );
        let controls = div()
            .w(px(64.))
            .h(px(28.))
            .flex()
            .items_center()
            .gap_1()
            .child(gpui_widgets::Tooltip::new(
                tr(language, "toolbar.theme"),
                theme_button,
            ))
            .child(gpui_widgets::Tooltip::new(
                tr(language, "toolbar.settings"),
                settings_button,
            ));
        let brand = div()
            .size(px(22.))
            .rounded(px(6.))
            .bg(theme::primary())
            .text_color(gpui::white())
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child("G");
        let title_bar = gpui_widgets::TitleBar::new(format!("Glyph · {title}"))
            .id("glyph-titlebar")
            .icon_element(brand)
            .window_icons(|kind, _| {
                let path = match kind {
                    gpui_widgets::WindowIconKind::Minimize => "M5 12h14",
                    gpui_widgets::WindowIconKind::Maximize => "M8 4h12v12H8z",
                    gpui_widgets::WindowIconKind::Restore => "M8 8V4h12v12h-4M4 8h12v12H4z",
                    gpui_widgets::WindowIconKind::Close => "M6 6l12 12M18 6L6 18",
                };
                common::line_icon(path, 14., theme::text_secondary()).into_any_element()
            })
            .extra_trailing(controls)
            .height(px(38.));
        let mut root = div()
            .id("glyph-root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(theme::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .on_action(cx.listener(Self::on_toggle_palette))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_new_markdown))
            .on_action(cx.listener(Self::on_open_markdown))
            .on_action(cx.listener(Self::on_save_markdown))
            .on_action(
                cx.listener(|this, _: &command_palette::Toggle, window, cx| {
                    this.open_palette(window, cx)
                }),
            )
            .child(title_bar)
            .child(
                div()
                    .h(body_height)
                    .flex_shrink_0()
                    .flex()
                    .child(self.render_activity_bar(cx, body_height))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(body_height)
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_1()
                                    .size_full()
                                    .min_w_0()
                                    .min_h_0()
                                    .child(self.render_tool(cx)),
                            ),
                    ),
            );
        if self.settings_open {
            root = root.child(self.render_settings(cx));
        }
        root = root.child(self.palette.clone());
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
        root.drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::primary_bg()))
            .can_drop(|value, _, _| value.downcast_ref::<ExternalPaths>().is_some())
            .on_drop::<ExternalPaths>(cx.listener(Self::on_drop))
    }
}

/// gpui 在 Windows 上没有隐藏/恢复窗口的公开 API，只能拿到原生句柄自行处理。
pub(crate) fn native_window_handle(window: &Window) -> Option<isize> {
    use raw_window_handle::RawWindowHandle;
    let handle = raw_window_handle::HasWindowHandle::window_handle(window)
        .ok()?
        .as_raw();
    match handle {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

fn common_field(label: String) -> gpui::Div {
    div()
        .px_2()
        .pt_1()
        .text_xs()
        .text_color(theme::text_secondary())
        .child(label)
}

fn apply_theme(theme: Theme, cx: &mut gpui::App) {
    crate::style::apply(theme, cx);
}

fn palette_items() -> Vec<PaletteItem> {
    let mut items = Vec::new();
    for tool in ToolId::ALL {
        items.push(PaletteItem::new(tr(
            glyph_core::Language::Zh,
            &format!("tools.{}", tool.key()),
        )));
        items.push(PaletteItem::new(tr(
            glyph_core::Language::En,
            &format!("tools.{}", tool.key()),
        )));
    }
    for language in [glyph_core::Language::Zh, glyph_core::Language::En] {
        for key in [
            "command.theme",
            "command.settings",
            "command.new",
            "command.open",
            "command.save",
        ] {
            items.push(PaletteItem::new(tr(language, key)));
        }
    }
    items
}

pub fn run() {
    let initial_path = std::env::args_os().nth(1).map(PathBuf::from);
    // 单实例：已有实例在跑时，把要打开的文件（若有）转发过去并唤起它，本进程直接退出。
    if !glyph_platform::single_instance::acquire(initial_path.as_deref()) {
        return;
    }
    gpui_platform::application().run(|cx| {
        gpui_widgets::text_input::bind_keys(cx);
        gpui_widgets::text_area::bind_keys(cx);
        command_palette::bind_keys(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-p", TogglePalette, None),
            KeyBinding::new("cmd-shift-p", TogglePalette, None),
            KeyBinding::new("ctrl-d", ToggleTheme, None),
            KeyBinding::new("cmd-d", ToggleTheme, None),
            KeyBinding::new("ctrl-n", NewMarkdown, None),
            KeyBinding::new("cmd-n", NewMarkdown, None),
            KeyBinding::new("ctrl-o", OpenMarkdown, None),
            KeyBinding::new("cmd-o", OpenMarkdown, None),
            KeyBinding::new("ctrl-s", SaveMarkdown, None),
            KeyBinding::new("cmd-s", SaveMarkdown, None),
        ]);
        let settings = Settings::load().unwrap_or_default();
        apply_theme(settings.theme, cx);
        let (system, events) = match SystemServices::init() {
            Ok(services) => (Some(services.0), Some(services.1)),
            Err(error) => {
                eprintln!("system services unavailable: {error}");
                (None, None)
            }
        };
        let hide_on_close = system
            .as_ref()
            .is_some_and(|services| services.tray_available());
        let mut options = gpui_widgets::transparent_titlebar_options("Glyph");
        options.window_bounds = Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(
            gpui::point(px(0.), px(0.)),
            gpui::size(px(1320.), px(850.)),
        )));
        options.window_min_size = Some(gpui::size(px(1200.), px(600.)));
        options.app_id = Some("dev.glyph.reader".into());
        cx.open_window(options, move |window, cx| {
            let hwnd = native_window_handle(window);
            window.on_window_should_close(cx, move |_, cx| {
                if !hide_on_close {
                    return true;
                }
                // 关闭 = 收进托盘（与 Tauri 版一致），托盘图标或菜单再唤回
                if hwnd.is_none_or(|handle| !system::set_window_visible(handle, false)) {
                    cx.hide();
                }
                false
            });
            let settings = cx.new(|_| settings);
            cx.new(|cx| {
                GlyphApp::new(
                    settings,
                    window.window_handle(),
                    system,
                    events,
                    initial_path,
                    cx,
                )
            })
        })
        .detach_and_log_err(cx);
        cx.defer(|cx| cx.refresh_windows());
        cx.activate(true);
    });
}
