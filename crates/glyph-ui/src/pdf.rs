use std::path::{Path, PathBuf};

use gpui::{
    BoxShadow, Context, CursorStyle, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div, hsla,
    point, prelude::*, px,
};
use gpui_widgets::{Button, Spinner, TextArea, TextInput, ToastItem, ToastStack, theme};

use crate::{common, style};
use glyph_core::Settings;
use glyph_core::i18n::tr;
use glyph_services::{error::GlyphError, pdf};

/// `.pdf-tabs` 的全部标签（原版 8 个 + iLovePDF 风格扩展）
const TABS: [&str; 18] = [
    "pdf.merge",
    "pdf.split",
    "pdf.rotate",
    "pdf.delete",
    "pdf.extract",
    "pdf.extractPages",
    "pdf.pdf2img",
    "pdf.img2pdf",
    "pdf.organize",
    "pdf.compress",
    "pdf.watermark",
    "pdf.pageNum",
    "pdf.crop",
    "pdf.unlock",
    "pdf.protect",
    "pdf.toMarkdown",
    "pdf.repair",
    "pdf.compare",
];
const ANGLES: [i32; 3] = [90, 180, 270];
const DPIS: [u32; 4] = [96, 150, 200, 300];
const COMP_LEVELS: [(&str, &str); 3] = [
    ("lossless", "pdf.compLossless"),
    ("balanced", "pdf.compBalanced"),
    ("extreme", "pdf.compExtreme"),
];
const WM_POS_KEYS: [&str; 5] = [
    "image.posCenter",
    "image.posNw",
    "image.posNe",
    "image.posSw",
    "image.posSe",
];
const WM_OPACITIES: [u8; 3] = [15, 30, 50];
const WM_COLOR_KEYS: [&str; 3] = ["pdf.colorGray", "pdf.colorRed", "pdf.colorBlue"];
const WM_COLORS: [[u8; 3]; 3] = [[110, 110, 110], [200, 40, 40], [40, 80, 200]];
const WM_ROTATE: [f32; 2] = [0.0, 45.0];
const PN_FORMATS: [&str; 4] = ["1", "1 / N", "Page 1 of N", "- 1 -"];
const PN_POS_KEYS: [&str; 6] = [
    "pdf.pnBC",
    "image.posSe",
    "image.posSw",
    "pdf.pnTC",
    "image.posNe",
    "image.posNw",
];

pub struct PdfTool {
    settings: Entity<Settings>,
    tab: usize,
    files: [Vec<PathBuf>; 18],
    ranges: Entity<TextInput>,
    rot_pages: Entity<TextInput>,
    angle: usize,
    del_pages: Entity<TextInput>,
    ext_pages: Entity<TextInput>,
    p2i_pages: Entity<TextInput>,
    p2i_format: usize,
    p2i_dpi: usize,
    org_order: Entity<TextInput>,
    comp_level: usize,
    wm_text: Entity<TextInput>,
    wm_pos: usize,
    wm_opacity: usize,
    wm_color: usize,
    wm_rotate: usize,
    pn_pages: Entity<TextInput>,
    pn_format: usize,
    pn_pos: usize,
    pn_start: Entity<TextInput>,
    crop_pages: Entity<TextInput>,
    crop_top: Entity<TextInput>,
    crop_bottom: Entity<TextInput>,
    crop_left: Entity<TextInput>,
    crop_right: Entity<TextInput>,
    unlock_pw: Entity<TextInput>,
    protect_pw: Entity<TextInput>,
    open_select: Option<&'static str>,
    extract: Entity<TextArea>,
    focus_handle: FocusHandle,
    language: glyph_core::Language,
    loading: bool,
    toasts: Vec<ToastItem>,
    toast_gen: u64,
}

impl PdfTool {
    pub fn new(settings: Entity<Settings>, cx: &mut Context<Self>) -> Self {
        let language = settings.read(cx).language;
        let field = |cx: &mut Context<Self>, placeholder: &'static str| {
            cx.new(|cx| {
                TextInput::new(cx)
                    .monospace()
                    .placeholder(tr(language, placeholder))
            })
        };
        Self {
            settings,
            tab: 0,
            files: Default::default(),
            ranges: field(cx, "pdf.phRanges"),
            rot_pages: field(cx, "pdf.phPages"),
            angle: 0,
            del_pages: field(cx, "pdf.phDel"),
            ext_pages: field(cx, "pdf.phPages"),
            p2i_pages: field(cx, "pdf.pdf2imgPagesPh"),
            p2i_format: 0,
            p2i_dpi: 1,
            org_order: field(cx, "pdf.phOrder"),
            comp_level: 0,
            wm_text: field(cx, "pdf.wmTextPh"),
            wm_pos: 0,
            wm_opacity: 1,
            wm_color: 0,
            wm_rotate: 0,
            pn_pages: field(cx, "pdf.phPages"),
            pn_format: 0,
            pn_pos: 0,
            pn_start: cx.new(|cx| TextInput::new(cx).placeholder("1")),
            crop_pages: field(cx, "pdf.phPages"),
            crop_top: field(cx, "pdf.marginPh"),
            crop_bottom: field(cx, "pdf.marginPh"),
            crop_left: field(cx, "pdf.marginPh"),
            crop_right: field(cx, "pdf.marginPh"),
            unlock_pw: cx.new(|cx| {
                TextInput::new(cx)
                    .masked(true)
                    .placeholder(tr(language, "pdf.passwordPh"))
            }),
            protect_pw: cx.new(|cx| {
                TextInput::new(cx)
                    .masked(true)
                    .placeholder(tr(language, "pdf.passwordPh"))
            }),
            open_select: None,
            extract: cx.new(|cx| {
                TextArea::new(cx)
                    .monospace()
                    .text_size(13.)
                    .height(px(160.))
                    .placeholder(tr(language, "pdf.extractPh"))
            }),
            focus_handle: cx.focus_handle(),
            language,
            loading: false,
            toasts: Vec::new(),
            toast_gen: 0,
        }
    }

    fn sync_language(&mut self, language: glyph_core::Language, cx: &mut Context<Self>) {
        if self.language == language {
            return;
        }
        self.language = language;
        let fields: [(&Entity<TextInput>, &str); 14] = [
            (&self.ranges, "pdf.phRanges"),
            (&self.rot_pages, "pdf.phPages"),
            (&self.del_pages, "pdf.phDel"),
            (&self.ext_pages, "pdf.phPages"),
            (&self.p2i_pages, "pdf.pdf2imgPagesPh"),
            (&self.org_order, "pdf.phOrder"),
            (&self.wm_text, "pdf.wmTextPh"),
            (&self.pn_pages, "pdf.phPages"),
            (&self.crop_pages, "pdf.phPages"),
            (&self.crop_top, "pdf.marginPh"),
            (&self.crop_bottom, "pdf.marginPh"),
            (&self.crop_left, "pdf.marginPh"),
            (&self.crop_right, "pdf.marginPh"),
            (&self.unlock_pw, "pdf.passwordPh"),
        ];
        for (field, key) in fields {
            field.update(cx, |input, _| input.set_placeholder(tr(language, key)));
        }
        self.protect_pw.update(cx, |input, _| {
            input.set_placeholder(tr(language, "pdf.passwordPh"))
        });
        self.extract.update(cx, |area, _| {
            area.set_placeholder(tr(language, "pdf.extractPh"))
        });
    }

    pub(crate) fn set_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.files[self.tab] = paths;
        cx.notify();
    }

    /// 原版 `app-file-drop` 面板分流：只认当前标签那类文件，合并/图片转 PDF 追加去重，其余单文件标签替换
    pub(crate) fn drop_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("");
        match drop_action(self.tab, extension) {
            DropAction::Ignore => {}
            DropAction::Replace => {
                self.files[self.tab] = vec![path];
                cx.notify();
            }
            DropAction::Append => {
                if push_unique(&mut self.files[self.tab], path) {
                    cx.notify();
                }
            }
        }
    }

    /// 原版 `showToast`：同屏只留一条，2600ms 后自动消失
    fn toast(&mut self, kind: ToastItem, cx: &mut Context<Self>) {
        self.toast_gen += 1;
        let generation = self.toast_gen;
        self.toasts.clear();
        self.toasts.push(kind);
        cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(2600))
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.toast_gen == generation && !this.toasts.is_empty() {
                    this.toasts.clear();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// 原版 `.pdf-drop`：点击弹系统选择框，拖拽走窗口级事件
    fn pick(&mut self, cx: &mut Context<Self>) {
        let images = self.tab == 7;
        let multiple = matches!(self.tab, 0 | 7 | 17);
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let paths = cx
                .background_executor()
                .spawn(async move {
                    let mut dialog = rfd::FileDialog::new();
                    if images {
                        dialog = dialog.add_filter("Image", &["png", "jpg", "jpeg", "webp", "bmp"]);
                    } else {
                        dialog = dialog.add_filter("PDF", &["pdf"]);
                    }
                    if multiple {
                        dialog.pick_files()
                    } else {
                        dialog.pick_file().map(|path| vec![path])
                    }
                })
                .await;
            let Some(paths) = paths else { return };
            entity.update(cx, |this, cx| {
                if multiple {
                    this.files[this.tab] = paths;
                } else if let Some(path) = paths.into_iter().next() {
                    this.files[this.tab] = vec![path];
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_text(
        &mut self,
        text: String,
        default_name: &'static str,
        filter: (&'static str, &'static [&'static str]),
        cx: &mut Context<Self>,
    ) {
        let language = self.settings.read(cx).language;
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    let dialog = rfd::FileDialog::new()
                        .add_filter(filter.0, filter.1)
                        .set_file_name(default_name);
                    let path = dialog.save_file()?;
                    Some(match std::fs::write(&path, &text) {
                        Ok(()) => Ok(path),
                        Err(error) => Err(error.to_string()),
                    })
                })
                .await;
            entity.update(cx, |this, cx| match out {
                Some(Ok(path)) => this.toast(
                    ToastItem::new(
                        tr(language, "pdf.done").replace("{out}", &path.display().to_string()),
                    )
                    .success(),
                    cx,
                ),
                Some(Err(message)) => this.toast(
                    ToastItem::new(tr(language, "pdf.failed").replace("{msg}", &message)).danger(),
                    cx,
                ),
                None => {}
            });
        })
        .detach();
    }

    /// 文本结果区下方的复制 / 保存按钮组（提取文字、Markdown、对比报告共用）
    fn output_buttons(
        &self,
        save_label: &'static str,
        default_name: &'static str,
        filter: (&'static str, &'static [&'static str]),
        cx: &mut Context<Self>,
    ) -> Div {
        let language = self.settings.read(cx).language;
        div()
            .mt(px(4.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                Button::new(tr(language, "pdf.copy"))
                    .secondary()
                    .disabled(self.extract.read(cx).text().is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let language = this.settings.read(cx).language;
                        let text = this.extract.read(cx).text().to_string();
                        match glyph_platform::system::copy_text(&text) {
                            Ok(()) => {
                                this.toast(ToastItem::new(tr(language, "pdf.copied")).success(), cx)
                            }
                            Err(error) => {
                                this.toast(ToastItem::new(error.to_string()).danger(), cx)
                            }
                        }
                    })),
            )
            .child(
                Button::new(tr(language, save_label))
                    .secondary()
                    .disabled(self.extract.read(cx).text().is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let text = this.extract.read(cx).text().to_string();
                        this.save_text(text, default_name, filter, cx);
                    })),
            )
    }

    fn reorder(&mut self, top: bool, cx: &mut Context<Self>) {
        let files = &mut self.files[self.tab];
        if files.len() < 2 {
            return;
        }
        if top {
            files.rotate_right(1);
        } else {
            files.rotate_left(1);
        }
        cx.notify();
    }

    /// 原版行拖拽换位：把 `from` 的文件插到 `to` 当前的位次
    fn move_row(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if reorder_rows(&mut self.files[self.tab], from, to) {
            cx.notify();
        }
    }

    fn run(&mut self, action: PdfAction, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let files = self.files[self.tab].clone();
        let needs_pair = matches!(action, PdfAction::Merge | PdfAction::Compare);
        if files.is_empty() || (needs_pair && files.len() < 2) {
            let key = if needs_pair {
                "pdf.needTwo"
            } else if matches!(action, PdfAction::Img2Pdf) {
                "pdf.needImg"
            } else {
                "pdf.pickFile"
            };
            self.toast(ToastItem::new(tr(language, key)).danger(), cx);
            return;
        }
        if matches!(action, PdfAction::Delete) && self.del_pages.read(cx).text().trim().is_empty() {
            self.toast(ToastItem::new(tr(language, "pdf.needPages")).danger(), cx);
            return;
        }
        if matches!(action, PdfAction::ExtractPages)
            && self.ext_pages.read(cx).text().trim().is_empty()
        {
            self.toast(
                ToastItem::new(tr(language, "pdf.needPagesKeep")).danger(),
                cx,
            );
            return;
        }
        let order = self.org_order.read(cx).text().trim().to_string();
        if matches!(action, PdfAction::Organize) && pdf::validate_order(&order).is_err() {
            self.toast(ToastItem::new(tr(language, "pdf.needOrder")).danger(), cx);
            return;
        }
        let watermark_text = self.wm_text.read(cx).text().to_string();
        if matches!(action, PdfAction::Watermark) && watermark_text.trim().is_empty() {
            self.toast(
                ToastItem::new(tr(language, "pdf.needWatermark")).danger(),
                cx,
            );
            return;
        }
        let mut crop_margins = [0.0f32; 4];
        if matches!(action, PdfAction::Crop) {
            let texts = [
                self.crop_top.read(cx).text().to_string(),
                self.crop_bottom.read(cx).text().to_string(),
                self.crop_left.read(cx).text().to_string(),
                self.crop_right.read(cx).text().to_string(),
            ];
            let mut valid = true;
            for (index, text) in texts.iter().enumerate() {
                match pdf::parse_crop_margin(text) {
                    Ok(value) => crop_margins[index] = value,
                    Err(_) => valid = false,
                }
            }
            if !valid || crop_margins.iter().all(|margin| *margin == 0.0) {
                self.toast(ToastItem::new(tr(language, "pdf.needCrop")).danger(), cx);
                return;
            }
        }
        let mut pn_start = 1u32;
        if matches!(action, PdfAction::PageNum) {
            let text = self.pn_start.read(cx).text().trim().to_string();
            if !text.is_empty() {
                match text.parse::<u32>() {
                    Ok(value) if value >= 1 => pn_start = value,
                    _ => {
                        self.toast(ToastItem::new(tr(language, "pdf.needStart")).danger(), cx);
                        return;
                    }
                }
            }
        }
        let password = if matches!(action, PdfAction::Unlock) {
            self.unlock_pw.read(cx).text().to_string()
        } else {
            self.protect_pw.read(cx).text().to_string()
        };
        if matches!(action, PdfAction::Protect) && password.is_empty() {
            self.toast(
                ToastItem::new(tr(language, "pdf.needPassword")).danger(),
                cx,
            );
            return;
        }
        let options = PdfOptions {
            ranges: self.ranges.read(cx).text().trim().to_string(),
            pages: self.rot_pages.read(cx).text().to_string(),
            angle: ANGLES[self.angle],
            del_pages: self.del_pages.read(cx).text().to_string(),
            ext_pages: self.ext_pages.read(cx).text().to_string(),
            p2i_pages: self.p2i_pages.read(cx).text().to_string(),
            format: if self.p2i_format == 0 { "png" } else { "jpg" },
            dpi: DPIS[self.p2i_dpi],
            order,
            compress_level: COMP_LEVELS[self.comp_level].0,
            watermark: watermark_text,
            wm_pos: self.wm_pos,
            wm_opacity: WM_OPACITIES[self.wm_opacity],
            wm_color: WM_COLORS[self.wm_color],
            wm_rotate: WM_ROTATE[self.wm_rotate],
            pn_pages: self.pn_pages.read(cx).text().to_string(),
            pn_format: self.pn_format,
            pn_pos: self.pn_pos,
            pn_start,
            crop_pages: self.crop_pages.read(cx).text().to_string(),
            crop_margins,
            password,
            done: tr(language, "pdf.done"),
            split_done: tr(language, "pdf.splitDone"),
            exported: tr(language, "pdf.pdf2imgDone"),
            compressed: tr(language, "pdf.compressed"),
        };
        self.loading = true;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { execute(action, &files, &options) })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Some(outcome)) => match outcome {
                        Outcome::Toast(text) => {
                            this.toast(ToastItem::new(text).success(), cx);
                        }
                        Outcome::Text(text) => {
                            let count = text.chars().count();
                            this.extract
                                .update(cx, |area, cx| area.set_text_silent(text, cx));
                            let message = if matches!(action, PdfAction::Markdown) {
                                tr(this.settings.read(cx).language, "pdf.markdownDone")
                                    .replace("{n}", &count.to_string())
                            } else {
                                options_extracted(this, count, cx)
                            };
                            this.toast(ToastItem::new(message).success(), cx);
                        }
                        Outcome::Compare(left, right) => {
                            let language = this.settings.read(cx).language;
                            let report = compare_report(&left, &right, language);
                            this.extract
                                .update(cx, |area, cx| area.set_text_silent(report, cx));
                            this.toast(
                                ToastItem::new(tr(language, "pdf.compareDone")).success(),
                                cx,
                            );
                        }
                    },
                    Ok(None) => {}
                    Err(error) => this.toast(
                        ToastItem::new(
                            tr(this.settings.read(cx).language, "pdf.failed")
                                .replace("{msg}", &error.to_string()),
                        )
                        .danger(),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// `pdf.extracted` 需要字符数，语言在闭包里再取一次
fn options_extracted(tool: &PdfTool, count: usize, cx: &mut gpui::App) -> String {
    tr(tool.settings.read(cx).language, "pdf.extracted").replace("{n}", &count.to_string())
}

#[derive(Clone, Copy)]
enum PdfAction {
    Merge,
    Split,
    Rotate,
    Delete,
    Extract,
    ExtractPages,
    Pdf2Img,
    Img2Pdf,
    Organize,
    Compress,
    Watermark,
    PageNum,
    Crop,
    Unlock,
    Protect,
    Markdown,
    Repair,
    Compare,
}

enum Outcome {
    Toast(String),
    Text(String),
    Compare(Vec<String>, Vec<String>),
}

struct PdfOptions {
    ranges: String,
    pages: String,
    angle: i32,
    del_pages: String,
    ext_pages: String,
    p2i_pages: String,
    format: &'static str,
    dpi: u32,
    order: String,
    compress_level: &'static str,
    watermark: String,
    wm_pos: usize,
    wm_opacity: u8,
    wm_color: [u8; 3],
    wm_rotate: f32,
    pn_pages: String,
    pn_format: usize,
    pn_pos: usize,
    pn_start: u32,
    crop_pages: String,
    crop_margins: [f32; 4],
    password: String,
    done: String,
    split_done: String,
    exported: String,
    compressed: String,
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.2} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn save_pdf(default_name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("PDF", &["pdf"])
        .set_file_name(default_name)
        .save_file()
}

/// 原版 `open({ directory: true })`：拆分 / PDF 转图片由用户选输出目录，取消则静默返回
fn pick_dir() -> Option<PathBuf> {
    rfd::FileDialog::new().pick_folder()
}

fn execute(
    action: PdfAction,
    files: &[PathBuf],
    options: &PdfOptions,
) -> Result<Option<Outcome>, GlyphError> {
    let first = files.first().expect("run validates source files");
    let PdfOptions {
        ranges,
        pages,
        angle,
        del_pages,
        ext_pages,
        p2i_pages,
        format,
        dpi,
        order,
        compress_level,
        watermark,
        wm_pos,
        wm_opacity,
        wm_color,
        wm_rotate,
        pn_pages,
        pn_format,
        pn_pos,
        pn_start,
        crop_pages,
        crop_margins,
        password,
        done,
        split_done,
        exported,
        compressed,
    } = options;
    match action {
        PdfAction::Merge => {
            let Some(out) = save_pdf("merged.pdf") else {
                return Ok(None);
            };
            let paths = files
                .iter()
                .map(|path| path.to_string_lossy().to_string())
                .collect::<Vec<_>>();
            pdf::merge(&paths, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Split => {
            let Some(dir) = pick_dir() else {
                return Ok(None);
            };
            if ranges.is_empty() {
                pdf::split(first, &dir)?;
            } else {
                pdf::split_ranges(first, ranges, &dir)?;
            }
            Ok(Some(Outcome::Toast(
                split_done.replace("{dir}", &dir.display().to_string()),
            )))
        }
        PdfAction::Rotate => {
            let Some(out) = save_pdf("rotated.pdf") else {
                return Ok(None);
            };
            pdf::rotate(first, pages, *angle, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Delete => {
            let Some(out) = save_pdf("deleted.pdf") else {
                return Ok(None);
            };
            pdf::delete(first, del_pages, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Extract => Ok(Some(Outcome::Text(pdf::extract_text(first)?))),
        PdfAction::ExtractPages => {
            let Some(out) = save_pdf("extracted.pdf") else {
                return Ok(None);
            };
            pdf::extract(first, ext_pages, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Pdf2Img => {
            let Some(dir) = pick_dir() else {
                return Ok(None);
            };
            pdf::to_images(first, p2i_pages, *dpi, format, &dir)?;
            Ok(Some(Outcome::Toast(
                exported.replace("{dir}", &dir.display().to_string()),
            )))
        }
        PdfAction::Img2Pdf => {
            let Some(out) = save_pdf("images.pdf") else {
                return Ok(None);
            };
            let images = files.iter().map(PathBuf::as_path).collect::<Vec<_>>();
            pdf::images_to_pdf(&images, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Organize => {
            let Some(out) = save_pdf("organized.pdf") else {
                return Ok(None);
            };
            pdf::organize(first, order, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Compress => {
            let Some(out) = save_pdf("compressed.pdf") else {
                return Ok(None);
            };
            let (before, after) = pdf::compress(first, compress_level, &out)?;
            Ok(Some(Outcome::Toast(
                compressed
                    .replace("{out}", &out.display().to_string())
                    .replace("{before}", &format_bytes(before))
                    .replace("{after}", &format_bytes(after)),
            )))
        }
        PdfAction::Watermark => {
            let Some(out) = save_pdf("watermarked.pdf") else {
                return Ok(None);
            };
            pdf::watermark(
                first,
                watermark,
                *wm_pos,
                *wm_opacity,
                *wm_color,
                *wm_rotate,
                &out,
            )?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::PageNum => {
            let Some(out) = save_pdf("numbered.pdf") else {
                return Ok(None);
            };
            pdf::add_page_numbers(first, pn_pages, *pn_format, *pn_pos, *pn_start, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Crop => {
            let Some(out) = save_pdf("cropped.pdf") else {
                return Ok(None);
            };
            pdf::crop(first, crop_pages, *crop_margins, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Unlock => {
            let Some(out) = save_pdf("unlocked.pdf") else {
                return Ok(None);
            };
            pdf::unlock(first, password, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Protect => {
            let Some(out) = save_pdf("protected.pdf") else {
                return Ok(None);
            };
            pdf::protect(first, password, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Markdown => Ok(Some(Outcome::Text(pdf::to_markdown(first)?))),
        PdfAction::Repair => {
            let Some(out) = save_pdf("repaired.pdf") else {
                return Ok(None);
            };
            pdf::repair(first, &out)?;
            Ok(Some(Outcome::Toast(
                done.replace("{out}", &out.display().to_string()),
            )))
        }
        PdfAction::Compare => {
            let other = files
                .get(1)
                .ok_or_else(|| GlyphError::Internal("至少选择两个 PDF".into()))?;
            let (left, right) = pdf::compare_pages(first, other)?;
            Ok(Some(Outcome::Compare(left, right)))
        }
    }
}

/// 把两个 PDF 的按页文本生成为带增删标记的 Markdown 对比报告
fn clean_page_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

fn compare_report(left: &[String], right: &[String], language: glyph_core::Language) -> String {
    use similar::{ChangeTag, TextDiff};
    let total = left.len().max(right.len());
    let mut sections: Vec<String> = Vec::new();
    let mut changed = 0usize;
    for index in 0..total {
        let title = tr(language, "pdf.comparePage").replace("{n}", &(index + 1).to_string());
        let body = match (left.get(index), right.get(index)) {
            (Some(a), Some(b)) => {
                let a = clean_page_lines(a).join("\n");
                let b = clean_page_lines(b).join("\n");
                let mut lines = String::new();
                let mut differing = 0usize;
                for change in TextDiff::from_lines(&a, &b).iter_all_changes() {
                    let tag = match change.tag() {
                        ChangeTag::Equal => " ",
                        ChangeTag::Insert => "+",
                        ChangeTag::Delete => "-",
                    };
                    if !matches!(change.tag(), ChangeTag::Equal) {
                        differing += 1;
                    }
                    lines.push_str(&format!(
                        "{tag} {}\n",
                        change.value().trim_end_matches(['\n', '\r'])
                    ));
                }
                if differing == 0 {
                    tr(language, "pdf.compareSame")
                } else {
                    changed += 1;
                    lines.trim_end().to_string()
                }
            }
            (Some(a), None) => {
                changed += 1;
                let mut lines = format!("{}\n", tr(language, "pdf.compareOnlyA"));
                for line in clean_page_lines(a) {
                    lines.push_str(&format!("- {line}\n"));
                }
                lines.trim_end().to_string()
            }
            (None, Some(b)) => {
                changed += 1;
                let mut lines = format!("{}\n", tr(language, "pdf.compareOnlyB"));
                for line in clean_page_lines(b) {
                    lines.push_str(&format!("+ {line}\n"));
                }
                lines.trim_end().to_string()
            }
            (None, None) => String::new(),
        };
        sections.push(format!("## {title}\n\n{body}"));
    }
    let summary = tr(language, "pdf.compareSummary")
        .replace("{a}", &left.len().to_string())
        .replace("{b}", &right.len().to_string())
        .replace("{changed}", &changed.to_string());
    format!(
        "# {}\n\n{summary}\n\n{}",
        tr(language, "pdf.compareTitle"),
        sections.join("\n\n")
    )
}

/// 原版 SortableJS 的换位语义：把 `from` 落到 `to` 的位次，其余元素顺序不变。
/// 原地落放或下标越界（拖拽期间列表被改过）返回 `false`，列表保持不动。
fn reorder_rows<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from == to || from >= items.len() || to >= items.len() {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropAction {
    Ignore,
    Replace,
    Append,
}

/// 标签下标与 `TABS` 一致：0 合并、7 图片转 PDF、17 对比是多文件，其余都是单文件标签
fn drop_action(tab: usize, extension: &str) -> DropAction {
    let extension = extension.to_ascii_lowercase();
    if tab == 7 {
        return if matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
            DropAction::Append
        } else {
            DropAction::Ignore
        };
    }
    if extension != "pdf" {
        return DropAction::Ignore;
    }
    if matches!(tab, 0 | 17) {
        DropAction::Append
    } else {
        DropAction::Replace
    }
}

fn push_unique(files: &mut Vec<PathBuf>, path: PathBuf) -> bool {
    if files.contains(&path) {
        return false;
    }
    files.push(path);
    true
}

impl Focusable for PdfTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl common::DropdownHost for PdfTool {
    fn set_open_select(&mut self, id: Option<&'static str>) {
        self.open_select = id;
    }
}

/// 原版 `.pdf-drop`：1.5px 虚线、`--surface` 底、居中灰字
fn pdf_drop(
    label: String,
    on_click: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id("pdf-drop")
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .px(px(20.))
        .py(px(32.))
        .rounded(px(10.))
        // 原版 `border:1.5px dashed`，`border_1()` 只有 1px
        .border(px(1.5))
        .border_dashed()
        .border_color(theme::border())
        .bg(style::surface())
        .text_size(px(13.))
        .text_color(theme::text_secondary())
        .text_center()
        .cursor(gpui::CursorStyle::PointingHand)
        .child(label)
        .hover(|drop| {
            drop.border_color(theme::primary())
                .text_color(theme::primary())
                .bg(style::bg())
        })
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// 原版 `.pdf-path`：单文件路径条
fn pdf_path(path: &Path) -> impl IntoElement {
    div()
        .w_full()
        .overflow_hidden()
        .px(px(14.))
        .py(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme::border())
        .bg(style::surface())
        .text_size(px(13.))
        .font_family(style::MONO)
        .text_color(theme::text())
        .whitespace_nowrap()
        .text_ellipsis()
        .child(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string(),
        )
}

/// 原版 SortableJS 的行拖拽载荷：记住被拖起的是第几行
#[derive(Clone)]
struct RowDrag {
    index: usize,
}

/// 原版 `:deep(.sortable-drag)`：跟着鼠标的行浮层，主色描边 + 投影
struct DragGhost {
    name: SharedString,
}

impl Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme::primary())
            .bg(style::surface())
            .text_size(px(13.))
            .font_family(style::MONO)
            .text_color(theme::text())
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.18),
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(self.name.clone())
    }
}

/// 原版 `.pdf-list-head .list-tools button`：透明底 12px 灰字，禁用态只剩 35% 不透明度
fn head_tool(
    language: glyph_core::Language,
    key: &'static str,
    disabled: bool,
    cx: &gpui::Context<PdfTool>,
) -> gpui::Stateful<Div> {
    let button = div()
        .id(key)
        .px(px(10.))
        .py(px(3.))
        .rounded(px(5.))
        .text_size(px(12.))
        .text_color(theme::text_secondary())
        .child(tr(language, key));
    if disabled {
        return button.opacity(0.35);
    }
    button
        .cursor(CursorStyle::PointingHand)
        .hover(|button| button.bg(style::surface_hover()).text_color(theme::text()))
        .on_click(cx.listener(move |this, _, _, cx| match key {
            "pdf.toTop" => this.reorder(true, cx),
            "pdf.toBottom" => this.reorder(false, cx),
            _ => {
                this.files[this.tab].clear();
                cx.notify();
            }
        }))
}

/// 原版 `.pdf-list`：多选文件的排序列表，行首 `⋮⋮` 把手可拖拽换位
fn pdf_list(
    language: glyph_core::Language,
    files: &[PathBuf],
    entity: Entity<PdfTool>,
    cx: &gpui::Context<PdfTool>,
) -> impl IntoElement {
    let mut list = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::border())
        .bg(style::bg());
    list = list.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(4.))
            .px(px(8.))
            .pb(px(8.))
            .mb(px(4.))
            .border_b_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::text_secondary())
                    .child(tr(language, "pdf.selected").replace("{n}", &files.len().to_string())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(head_tool(language, "pdf.toTop", files.len() < 2, cx))
                    .child(head_tool(language, "pdf.toBottom", files.len() < 2, cx))
                    .child(head_tool(language, "pdf.clear", false, cx)),
            ),
    );
    for (index, path) in files.iter().enumerate() {
        let entity = entity.clone();
        let handle_name: SharedString = common::file_name(path).into();
        let name = handle_name.clone();
        list = list.child(
            div()
                .id(ElementId::NamedInteger("pdf-row".into(), index as u64))
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(7.))
                .border_1()
                .border_color(theme::border())
                .bg(style::surface())
                .hover(|row| row.border_color(theme::primary()))
                // 原版整行是 SortableJS 的拖放目标：落到哪一行，拖起的文件就插到那个位次
                .on_drop(cx.listener(move |this, drag: &RowDrag, _, cx| {
                    this.move_row(drag.index, index, cx);
                }))
                .child(
                    div()
                        .id(ElementId::NamedInteger("pdf-drag".into(), index as u64))
                        .flex_shrink_0()
                        .px(px(4.))
                        .text_size(px(14.))
                        .line_height(px(14.))
                        .text_color(theme::text_secondary())
                        .cursor(CursorStyle::OpenHand)
                        .child("⋮⋮")
                        .on_drag(RowDrag { index }, move |_, _, _, app| {
                            app.new(|_| DragGhost {
                                name: handle_name.clone(),
                            })
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .min_w(px(24.))
                        .h(px(22.))
                        .px(px(6.))
                        .rounded(px(4.))
                        .bg(style::bg())
                        .text_size(px(11.))
                        .font_family(style::MONO)
                        .text_color(theme::text_secondary())
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(13.))
                        .font_family(style::MONO)
                        .text_color(theme::text())
                        .child(name),
                )
                .child(
                    div()
                        .id(ElementId::NamedInteger("pdf-remove".into(), index as u64))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .w(px(26.))
                        .h(px(26.))
                        .rounded(px(5.))
                        .cursor(gpui::CursorStyle::PointingHand)
                        .text_size(px(13.))
                        .text_color(theme::text_secondary())
                        .child("✕")
                        .hover(|row| row.bg(style::error()).text_color(gpui::white()))
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |this, cx| {
                                if index < this.files[this.tab].len() {
                                    this.files[this.tab].remove(index);
                                }
                                cx.notify();
                            });
                        }),
                ),
        );
    }
    list
}

/// 原版 `.pdf-field`：12px 灰标签 + 控件
fn pdf_field(label: String, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text_secondary())
                .child(label),
        )
        .child(control)
}

/// 原版 `.btn-primary-lg`：`padding:10px 28px / 14px / 500 / radius 7`，禁用态是
/// `--border` 底 + 灰字。控件库的 Button 没有这一档尺寸，只能按 CSS 自己拼。
fn primary_large(
    label: String,
    disabled: bool,
    loading: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    let button = div()
        .id(ElementId::Name(label.clone().into()))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(28.))
        .py(px(10.))
        .rounded(px(7.))
        .text_size(px(14.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(if loading {
            Spinner::new()
                .size(px(14.))
                .color(style::accent_fg())
                .into_any_element()
        } else {
            div().child(label).into_any_element()
        });
    if disabled || loading {
        return button
            .bg(theme::border())
            .text_color(theme::text_secondary());
    }
    button
        .cursor(CursorStyle::PointingHand)
        .bg(theme::primary())
        .text_color(style::accent_fg())
        .hover(|button| button.bg(theme::primary_hover()))
        .on_click(on_click)
}

impl Render for PdfTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        self.sync_language(language, cx);
        let active = self.tab;
        let entity = cx.entity();
        let mut tabs = common::tab_bar(4., 20., 10.);
        for (index, key) in TABS.into_iter().enumerate() {
            tabs = tabs.child(
                common::tab_pill(
                    ElementId::NamedInteger("pdf-tab".into(), index as u64),
                    tr(language, key),
                    index == active,
                    16.,
                    7.,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = index;
                    this.open_select = None;
                    cx.notify();
                })),
            );
        }
        let files = self.files[active].clone();
        let has_file = !files.is_empty();
        let loading = self.loading;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            // 原版 `.pdf-panel{max-width:720px}`：交叉轴 stretch 会盖掉 max_w，
            // 所以 body 用 items_start，面板自己撑满再限宽
            .w_full()
            .max_w(px(720.))
            .child(pdf_drop(
                tr(
                    language,
                    if active == 7 {
                        "pdf.dropOrPickImg"
                    } else {
                        "pdf.dropOrPick"
                    },
                ),
                {
                    let entity = entity.clone();
                    move |_, app| {
                        entity.update(app, |this, cx| this.pick(cx));
                    }
                },
            ));
        match active {
            0 | 7 => {
                // 原版把列表和按钮一起塞进 `v-if="mergeFiles.length"`：没选文件时整块都不出现，
                // 列表和按钮行之间只有 `.btn-row` 自己的 4px 上边距，不吃面板的 16px 间距
                if has_file {
                    let label = tr(
                        language,
                        if active == 0 {
                            "pdf.doMerge"
                        } else {
                            "pdf.doImg2Pdf"
                        },
                    );
                    panel = panel.child(
                        div()
                            .flex()
                            .flex_col()
                            .child(pdf_list(language, &files, entity.clone(), cx))
                            .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                                primary_large(
                                    label,
                                    active == 0 && files.len() < 2,
                                    loading,
                                    cx.listener(move |this, _, _, cx| {
                                        this.run(
                                            if active == 0 {
                                                PdfAction::Merge
                                            } else {
                                                PdfAction::Img2Pdf
                                            },
                                            cx,
                                        );
                                    }),
                                ),
                            )),
                    );
                }
            }
            1 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(tr(language, "pdf.ranges"), self.ranges.clone()))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doSplit"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Split, cx)),
                        ),
                    ));
            }
            2 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(tr(language, "pdf.pages"), self.rot_pages.clone()))
                    .child(pdf_field(
                        tr(language, "pdf.angle"),
                        // 原版 `.seg` 是 inline-flex：包一层行容器让它按内容收宽
                        div().flex().items_center().child(common::seg(
                            "pdf-angle",
                            ANGLES.map(|angle| format!("{angle}°")),
                            self.angle,
                            common::SegStyle::roomy(),
                            cx.listener(|this, index, _, cx| {
                                this.angle = *index;
                                cx.notify();
                            }),
                        )),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doRotate"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Rotate, cx)),
                        ),
                    ));
            }
            3 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.pagesDel"),
                        self.del_pages.clone(),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doDelete"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Delete, cx)),
                        ),
                    ));
            }
            4 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doExtract"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Extract, cx)),
                        ),
                    ))
                    .child(self.extract.clone())
                    .child(self.output_buttons(
                        "pdf.saveTxt",
                        "extracted.txt",
                        ("Text", &["txt"]),
                        cx,
                    ));
            }
            5 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.pagesKeep"),
                        self.ext_pages.clone(),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doExtractPages"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::ExtractPages, cx)),
                        ),
                    ));
            }
            6 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.pdf2imgPages"),
                        self.p2i_pages.clone(),
                    ))
                    .child(pdf_field(
                        tr(language, "pdf.pdf2imgFormat"),
                        common::dropdown(
                            "pdf-format",
                            ["PNG", "JPEG"],
                            self.p2i_format,
                            self.open_select == Some("pdf-format"),
                            cx,
                            |this, index, _| this.p2i_format = index,
                        ),
                    ))
                    .child(pdf_field(
                        tr(language, "pdf.pdf2imgDpi"),
                        common::dropdown(
                            "pdf-dpi",
                            DPIS.map(|dpi| dpi.to_string()),
                            self.p2i_dpi,
                            self.open_select == Some("pdf-dpi"),
                            cx,
                            |this, index, _| this.p2i_dpi = index,
                        ),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doPdf2Img"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Pdf2Img, cx)),
                        ),
                    ));
            }
            8 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(tr(language, "pdf.order"), self.org_order.clone()))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doOrganize"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Organize, cx)),
                        ),
                    ));
            }
            9 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                let levels = COMP_LEVELS
                    .iter()
                    .map(|(_, key)| tr(language, key).to_string());
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.compLevel"),
                        common::dropdown(
                            "pdf-comp-level",
                            levels,
                            self.comp_level,
                            self.open_select == Some("pdf-comp-level"),
                            cx,
                            |this, index, _| this.comp_level = index,
                        ),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doCompress"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Compress, cx)),
                        ),
                    ));
            }
            10 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                let positions = WM_POS_KEYS.iter().map(|key| tr(language, key).to_string());
                let colors = WM_COLOR_KEYS
                    .iter()
                    .map(|key| tr(language, key).to_string());
                let rotates = WM_ROTATE.map(|angle| format!("{}°", angle as i32));
                panel = panel
                    .child(pdf_field(tr(language, "pdf.wmText"), self.wm_text.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.wmPos"),
                                common::dropdown(
                                    "pdf-wm-pos",
                                    positions,
                                    self.wm_pos,
                                    self.open_select == Some("pdf-wm-pos"),
                                    cx,
                                    |this, index, _| this.wm_pos = index,
                                ),
                            )))
                            .child(div().w(px(140.)).child(pdf_field(
                                tr(language, "pdf.wmOpacity"),
                                common::dropdown(
                                    "pdf-wm-opacity",
                                    WM_OPACITIES.map(|value| format!("{value}%")),
                                    self.wm_opacity,
                                    self.open_select == Some("pdf-wm-opacity"),
                                    cx,
                                    |this, index, _| this.wm_opacity = index,
                                ),
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.wmColor"),
                                common::dropdown(
                                    "pdf-wm-color",
                                    colors,
                                    self.wm_color,
                                    self.open_select == Some("pdf-wm-color"),
                                    cx,
                                    |this, index, _| this.wm_color = index,
                                ),
                            )))
                            .child(div().w(px(140.)).child(pdf_field(
                                tr(language, "pdf.wmRotate"),
                                common::dropdown(
                                    "pdf-wm-rotate",
                                    rotates,
                                    self.wm_rotate,
                                    self.open_select == Some("pdf-wm-rotate"),
                                    cx,
                                    |this, index, _| this.wm_rotate = index,
                                ),
                            ))),
                    )
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doWatermark"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Watermark, cx)),
                        ),
                    ));
            }
            11 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                let positions = PN_POS_KEYS.iter().map(|key| tr(language, key).to_string());
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.pdf2imgPages"),
                        self.pn_pages.clone(),
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.pnFormat"),
                                common::dropdown(
                                    "pdf-pn-format",
                                    PN_FORMATS.map(|item| item.to_string()),
                                    self.pn_format,
                                    self.open_select == Some("pdf-pn-format"),
                                    cx,
                                    |this, index, _| this.pn_format = index,
                                ),
                            )))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.pnPos"),
                                common::dropdown(
                                    "pdf-pn-pos",
                                    positions,
                                    self.pn_pos,
                                    self.open_select == Some("pdf-pn-pos"),
                                    cx,
                                    |this, index, _| this.pn_pos = index,
                                ),
                            ))),
                    )
                    .child(div().w(px(160.)).child(pdf_field(
                        tr(language, "pdf.pnStart"),
                        self.pn_start.clone(),
                    )))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doPageNum"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::PageNum, cx)),
                        ),
                    ));
            }
            12 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.pdf2imgPages"),
                        self.crop_pages.clone(),
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.cropTop"),
                                self.crop_top.clone(),
                            )))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.cropBottom"),
                                self.crop_bottom.clone(),
                            )))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.cropLeft"),
                                self.crop_left.clone(),
                            )))
                            .child(div().flex_1().child(pdf_field(
                                tr(language, "pdf.cropRight"),
                                self.crop_right.clone(),
                            ))),
                    )
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doCrop"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Crop, cx)),
                        ),
                    ));
            }
            13 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.password"),
                        self.unlock_pw.clone(),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doUnlock"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Unlock, cx)),
                        ),
                    ));
            }
            14 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(pdf_field(
                        tr(language, "pdf.password"),
                        self.protect_pw.clone(),
                    ))
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doProtect"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Protect, cx)),
                        ),
                    ));
            }
            15 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel
                    .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                        primary_large(
                            tr(language, "pdf.doMarkdown"),
                            !has_file,
                            loading,
                            cx.listener(|this, _, _, cx| this.run(PdfAction::Markdown, cx)),
                        ),
                    ))
                    .child(self.extract.clone())
                    .child(self.output_buttons(
                        "pdf.saveMd",
                        "document.md",
                        ("Markdown", &["md"]),
                        cx,
                    ));
            }
            16 => {
                if has_file {
                    panel = panel.child(pdf_path(&files[0]));
                }
                panel = panel.child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                    primary_large(
                        tr(language, "pdf.doRepair"),
                        !has_file,
                        loading,
                        cx.listener(|this, _, _, cx| this.run(PdfAction::Repair, cx)),
                    ),
                ));
            }
            _ => {
                if has_file {
                    panel = panel
                        .child(common::field_label(tr(language, "pdf.compareHint")))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(pdf_list(language, &files, entity.clone(), cx))
                                .child(div().mt(px(4.)).flex().items_center().gap(px(10.)).child(
                                    primary_large(
                                        tr(language, "pdf.doCompare"),
                                        files.len() < 2,
                                        loading,
                                        cx.listener(|this, _, _, cx| {
                                            this.run(PdfAction::Compare, cx)
                                        }),
                                    ),
                                )),
                        );
                    if !self.extract.read(cx).text().is_empty() {
                        panel = panel.child(self.extract.clone()).child(self.output_buttons(
                            "pdf.saveTxt",
                            "compare.txt",
                            ("Text", &["txt"]),
                            cx,
                        ));
                    }
                }
            }
        }
        let mut root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(style::bg())
            .text_color(theme::text())
            .track_focus(&self.focus_handle(cx))
            .child(tabs)
            .child(
                div()
                    .id("pdf-body")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .items_start()
                    .px(px(28.))
                    .py(px(24.))
                    .child(panel),
            );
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
        root
    }
}

#[cfg(test)]
mod tests {
    use super::{DropAction, compare_report, drop_action, push_unique, reorder_rows};
    use glyph_core::Language;
    use std::path::PathBuf;

    fn rows<'a>(items: &'a [&'a str], from: usize, to: usize) -> Vec<&'a str> {
        let mut list: Vec<&str> = items.to_vec();
        reorder_rows(&mut list, from, to);
        list
    }

    #[test]
    fn drag_reorder_matches_sortablejs() {
        // 往下拖到第 3 行：占据那个位次，中间元素依次前移
        assert_eq!(rows(&["a", "b", "c", "d"], 0, 2), ["b", "c", "a", "d"]);
        // 往上拖到第 2 行
        assert_eq!(rows(&["a", "b", "c", "d"], 3, 1), ["a", "d", "b", "c"]);
        // 相邻换位
        assert_eq!(rows(&["a", "b", "c"], 1, 0), ["b", "a", "c"]);
        // 原地落放什么都不动
        assert_eq!(rows(&["a", "b", "c"], 1, 1), ["a", "b", "c"]);
        assert_eq!(rows(&["a"], 0, 0), ["a"]);
    }

    #[test]
    fn stale_indices_leave_the_list_untouched() {
        // 拖拽途中点了 ✕，落放时下标已经越界
        assert_eq!(rows(&["a", "b"], 2, 0), ["a", "b"]);
        assert_eq!(rows(&["a", "b"], 0, 5), ["a", "b"]);
    }

    #[test]
    fn drop_matrix_matches_legacy() {
        // 单文件标签（拆分/旋转/删除/提取/提取页/PDF 转图片 + 整理/压缩/水印/页码/裁剪/解锁/加密/转 Markdown/修复）只收 PDF 且替换
        for tab in (1..=6).chain(8..=16) {
            assert_eq!(drop_action(tab, "pdf"), DropAction::Replace, "tab {tab}");
            assert_eq!(drop_action(tab, "PDF"), DropAction::Replace, "tab {tab}");
            assert_eq!(drop_action(tab, "png"), DropAction::Ignore, "tab {tab}");
            assert_eq!(drop_action(tab, "txt"), DropAction::Ignore, "tab {tab}");
        }
        // 合并 / 对比：PDF 追加，其他忽略
        for tab in [0, 17] {
            assert_eq!(drop_action(tab, "pdf"), DropAction::Append, "tab {tab}");
            assert_eq!(drop_action(tab, "jpg"), DropAction::Ignore, "tab {tab}");
        }
        // 图片转 PDF：五类图片追加，PDF/其他忽略
        for ext in ["png", "jpg", "jpeg", "webp", "bmp", "PNG", "JPG"] {
            assert_eq!(drop_action(7, ext), DropAction::Append, "{ext}");
        }
        for ext in ["pdf", "gif", "tif", "txt", ""] {
            assert_eq!(drop_action(7, ext), DropAction::Ignore, "{ext}");
        }
    }

    #[test]
    fn compare_report_marks_changed_and_extra_pages() {
        let left = vec!["Alpha\nSame line".to_string(), "Second page A".to_string()];
        let right = vec!["Alpha\nChanged line".to_string()];
        let report = compare_report(&left, &right, Language::Zh);
        assert!(report.starts_with("# PDF 对比报告\n\n"), "{report}");
        assert!(report.contains("A 2 页 · B 1 页 · 2 页有差异"), "{report}");
        assert!(
            report.contains("## 第 1 页\n\n  Alpha\n- Same line\n+ Changed line"),
            "{report}"
        );
        assert!(
            report.contains("## 第 2 页\n\n此页仅在 A 中\n- Second page A"),
            "{report}"
        );

        let same = compare_report(&left[..1], &left[..1], Language::En);
        assert!(same.contains("## Page 1\n\n(identical)"), "{same}");
        assert!(same.contains("A 1 pages · B 1 pages · 0 changed"), "{same}");
    }

    #[test]
    fn append_dedups_by_path() {
        let mut files = Vec::new();
        assert!(push_unique(&mut files, PathBuf::from("a.pdf")));
        assert!(!push_unique(&mut files, PathBuf::from("a.pdf")));
        assert!(push_unique(&mut files, PathBuf::from("b.pdf")));
        assert_eq!(files, [PathBuf::from("a.pdf"), PathBuf::from("b.pdf")]);
    }
}
