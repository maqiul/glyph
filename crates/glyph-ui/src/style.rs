//! 把原版 `assets/main.css` 的设计令牌逐值搬到 gpui-widgets 的三层 token 体系上。
//!
//! 控件库默认是 antdv-next 的色板（主色 `#1677ff`、中性色按 alpha 派生），
//! 和原版的 GitHub 风格色板（`#0969da` / `#f6f8fa` / `#d0d7de` / 13px 正文）对不上，
//! 所以这里先按种子重新派生，再把每个别名令牌钉死到原版的具体取值。

use glyph_core::Theme as AppTheme;
use gpui::{Hsla, rgb};
use gpui_widgets::Theme;
use gpui_widgets::theme::{self, Appearance, Seed, Tokens};

/// 原版 CSS 变量的一份快照，浅色 / 深色各一份
struct Pal {
    bg: u32,
    surface: u32,
    surface_hover: u32,
    text: u32,
    muted: u32,
    subtle: u32,
    placeholder: u32,
    border: u32,
    border_soft: u32,
    accent: u32,
    accent_hover: u32,
    accent_active: u32,
    accent_bg: u32,
    accent_border: u32,
    accent_border_hover: u32,
    accent_fg: u32,
    tint: f32,
    error: u32,
    error_hover: u32,
    error_active: u32,
    error_bg: u32,
    error_border: u32,
    success: u32,
    success_active: u32,
    success_bg: u32,
    success_border: u32,
    success_text: u32,
    warning: u32,
    warning_active: u32,
    warning_bg: u32,
    warning_border: u32,
    warning_text: u32,
    solid: u32,
    solid_hover: u32,
    spotlight: u32,
    highlight: u32,
}

const LIGHT: Pal = Pal {
    bg: 0xffffff,
    surface: 0xf6f8fa,
    surface_hover: 0xeef1f5,
    text: 0x1f2328,
    muted: 0x656d76,
    subtle: 0x818b98,
    placeholder: 0x6e7781,
    border: 0xd0d7de,
    border_soft: 0xd8dee4,
    accent: 0x0969da,
    accent_hover: 0x0860c7,
    accent_active: 0x0757ba,
    accent_bg: 0xddf4ff,
    accent_border: 0x80ccff,
    accent_border_hover: 0x54aeff,
    accent_fg: 0xffffff,
    tint: 1.0,
    error: 0xcf222e,
    error_hover: 0xa40e26,
    error_active: 0x86181d,
    error_bg: 0xffebe9,
    error_border: 0xff8182,
    success: 0x2da44e,
    success_active: 0x238636,
    success_bg: 0xdafbe1,
    success_border: 0x4ac26b,
    success_text: 0x1a7f37,
    warning: 0x9a6700,
    warning_active: 0x663900,
    warning_bg: 0xfff8c5,
    warning_border: 0xd4a72c,
    warning_text: 0x7d4e00,
    solid: 0x24292f,
    solid_hover: 0x1b1f23,
    spotlight: 0x1b1f23,
    highlight: 0xfff9c5,
};

const DARK: Pal = Pal {
    bg: 0x0d1117,
    surface: 0x161b22,
    surface_hover: 0x21262d,
    text: 0xe6edf3,
    muted: 0x8b949e,
    subtle: 0x6e7681,
    placeholder: 0x6e7681,
    border: 0x30363d,
    border_soft: 0x21262d,
    accent: 0x58a6ff,
    accent_hover: 0x79c0ff,
    accent_active: 0x388bfd,
    accent_bg: 0x388bfd,
    accent_border: 0x1f6feb,
    accent_border_hover: 0x388bfd,
    accent_fg: 0x0d1117,
    tint: 0.15,
    error: 0xf85149,
    error_hover: 0xff7b72,
    error_active: 0xda3633,
    error_bg: 0xf85149,
    error_border: 0xf85149,
    success: 0x3fb950,
    success_active: 0x2ea043,
    success_bg: 0x238636,
    success_border: 0x238636,
    success_text: 0x3fb950,
    warning: 0xd29922,
    warning_active: 0xbb8009,
    warning_bg: 0xd29922,
    warning_border: 0x9e6a03,
    warning_text: 0xe3b000,
    solid: 0xf6f8fa,
    solid_hover: 0xffffff,
    spotlight: 0x6e7681,
    highlight: 0xbb8009,
};

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

fn tint(color: u32, alpha: f32) -> Hsla {
    Hsla {
        a: alpha,
        ..hex(color)
    }
}

/// 原版 `--font-mono` 落到本机可用族（与 `set_mono_family` 保持一致）
pub const MONO: &str = "Consolas";

fn appearance_of(mode: AppTheme) -> Appearance {
    match mode {
        AppTheme::Light => Appearance::Light,
        AppTheme::Dark => Appearance::Dark,
    }
}

/// 应用原版配色：种子先重新派生一遍，保证未逐值覆盖的令牌也落在同一套色板上
pub fn apply(mode: AppTheme, cx: &mut gpui::App) {
    let dark = mode == AppTheme::Dark;
    let pal = if dark { &DARK } else { &LIGHT };
    let color = |value: u32| gpui_widgets::theme::Color::from(hex(value));
    let seed = Seed {
        color_primary: color(pal.accent),
        color_error: color(pal.error),
        color_success: color(pal.success),
        color_warning: color(pal.warning),
        color_info: color(pal.accent),
        color_link: Some(color(pal.accent)),
        color_text_base: Some(color(pal.text)),
        color_bg_base: Some(color(pal.bg)),
        font_size: 14.0,
        border_radius: 6.0,
        control_height: 30.0,
        ..Default::default()
    };
    let mut theme = Theme::new(seed, appearance_of(mode));
    tune(&mut theme.tokens, pal);
    theme::set_theme(theme);
    theme::set_mono_family(Some(MONO));
    theme::set_scrollbar_thumb(Some(tint(pal.muted, if dark { 0.45 } else { 0.35 })));
    theme::set_scrollbar_track(Some(tint(pal.border, if dark { 0.25 } else { 0.15 })));
    cx.refresh_windows();
}

fn tune(t: &mut Tokens, p: &Pal) {
    // ---- 主色族 ----
    t.color_primary = hex(p.accent);
    t.color_primary_hover = hex(p.accent_hover);
    t.color_primary_active = hex(p.accent_active);
    t.color_primary_bg = tint(p.accent_bg, p.tint);
    t.color_primary_bg_hover = tint(p.accent_bg, (p.tint + 0.1).min(1.0));
    t.color_primary_border = hex(p.accent_border);
    t.color_primary_border_hover = hex(p.accent_border_hover);
    t.color_primary_text = hex(p.accent);
    t.color_primary_text_hover = hex(p.accent_hover);
    t.color_primary_text_active = hex(p.accent_active);
    t.color_primary_outline = tint(p.accent, 0.3);

    // ---- 功能色族 ----
    t.color_error = hex(p.error);
    t.color_error_hover = hex(p.error_hover);
    t.color_error_active = hex(p.error_active);
    t.color_error_bg = tint(p.error_bg, p.tint);
    t.color_error_bg_hover = tint(p.error_bg, (p.tint + 0.1).min(1.0));
    t.color_error_bg_active = tint(p.error_bg, (p.tint + 0.2).min(1.0));
    t.color_error_bg_filled_hover = hex(p.error_hover);
    t.color_error_border = hex(p.error_border);
    t.color_error_border_hover = hex(p.error_border);
    t.color_error_text = hex(p.error);
    t.color_error_text_hover = hex(p.error_hover);
    t.color_error_text_active = hex(p.error);
    t.color_error_outline = tint(p.error, 0.3);

    t.color_success = hex(p.success);
    t.color_success_hover = hex(p.success);
    t.color_success_active = hex(p.success_active);
    t.color_success_bg = tint(p.success_bg, p.tint);
    t.color_success_bg_hover = tint(p.success_bg, (p.tint + 0.1).min(1.0));
    t.color_success_border = hex(p.success_border);
    t.color_success_border_hover = hex(p.success_border);
    t.color_success_text = hex(p.success_text);
    t.color_success_text_hover = hex(p.success);
    t.color_success_text_active = hex(p.success_text);

    t.color_warning = hex(p.warning);
    t.color_warning_hover = hex(p.warning_text);
    t.color_warning_active = hex(p.warning_active);
    t.color_warning_bg = tint(p.warning_bg, p.tint);
    t.color_warning_bg_hover = tint(p.warning_bg, (p.tint + 0.1).min(1.0));
    t.color_warning_border = hex(p.warning_border);
    t.color_warning_border_hover = hex(p.warning_border);
    t.color_warning_text = hex(p.warning_text);
    t.color_warning_text_hover = hex(p.warning);
    t.color_warning_text_active = hex(p.warning_text);
    t.color_warning_outline = tint(p.warning, 0.3);

    t.color_info = hex(p.accent);
    t.color_info_hover = hex(p.accent_hover);
    t.color_info_active = hex(p.accent_active);
    t.color_info_bg = tint(p.accent_bg, p.tint);
    t.color_info_bg_hover = tint(p.accent_bg, (p.tint + 0.1).min(1.0));
    t.color_info_border = hex(p.accent_border);
    t.color_info_border_hover = hex(p.accent_border_hover);
    t.color_info_text = hex(p.accent);
    t.color_info_text_hover = hex(p.accent_hover);
    t.color_info_text_active = hex(p.accent_active);

    t.color_link = hex(p.accent);
    t.color_link_hover = hex(p.accent_hover);
    t.color_link_active = hex(p.accent_active);

    // ---- 中性色 ----
    t.color_text_base = hex(p.text);
    t.color_bg_base = hex(p.bg);
    t.color_text = hex(p.text);
    t.color_text_secondary = hex(p.muted);
    t.color_text_tertiary = hex(p.subtle);
    t.color_text_quaternary = hex(p.subtle);
    t.color_text_placeholder = hex(p.placeholder);
    t.color_text_disabled = hex(p.subtle);
    t.color_text_heading = hex(p.text);
    t.color_text_label = hex(p.muted);
    t.color_text_description = hex(p.muted);
    t.color_text_light_solid = hex(p.accent_fg);

    t.color_fill = hex(p.surface_hover);
    t.color_fill_secondary = hex(p.surface_hover);
    t.color_fill_tertiary = hex(p.surface);
    t.color_fill_quaternary = hex(p.surface);
    t.color_fill_content = tint(p.surface, 0.6);
    t.color_fill_content_hover = hex(p.surface_hover);
    t.color_fill_alter = hex(p.surface);

    t.color_bg_layout = hex(p.bg);
    t.color_bg_container = hex(p.bg);
    t.color_bg_elevated = hex(p.bg);
    // 原版没有「禁用即灰底」这一层：readonly 输出框与输入框同为 --bg
    t.color_bg_container_disabled = hex(p.bg);
    t.color_bg_spotlight = hex(p.spotlight);
    t.color_bg_mask = tint(p.text, 0.4);
    t.color_bg_solid = hex(p.solid);
    t.color_bg_solid_hover = hex(p.solid_hover);
    t.color_bg_solid_active = hex(p.solid);

    t.color_border = hex(p.border);
    t.color_border_secondary = hex(p.border_soft);
    t.color_split = hex(p.border);
    t.color_border_bg = hex(p.bg);

    t.color_icon = hex(p.muted);
    t.color_icon_hover = hex(p.text);
    t.color_highlight = tint(p.highlight, if p.tint == 1.0 { 1.0 } else { 0.4 });

    // ---- 交互态 ----
    t.control_item_bg_hover = hex(p.surface_hover);
    t.control_item_bg_active = tint(p.accent_bg, p.tint);
    t.control_item_bg_active_hover = tint(p.accent_bg, (p.tint + 0.1).min(1.0));
    t.control_item_bg_active_disabled = tint(p.accent_bg, p.tint * 0.5);
    t.control_tmp_outline = tint(p.text, 0.06);
    t.color_bg_text_hover = hex(p.surface_hover);
    t.color_bg_text_active = hex(p.surface_hover);

    // ---- 字号 / 行高：原版正文 13px、次要文字 12px ----
    t.font_size = 13.0;
    t.font_size_sm = 12.0;
    t.font_size_lg = 15.0;
    t.font_size_xl = 17.0;
    t.font_size_icon = 14.0;
    t.line_height = 1.5;
    t.line_height_sm = 1.4;
    t.line_height_lg = 1.5;
    t.font_height = 20.0;
    t.font_height_sm = 18.0;
    t.font_height_lg = 22.0;
    t.font_weight_strong = 600.0;

    // ---- 控件尺寸 / 圆角 ----
    t.control_height = 30.0;
    t.control_height_sm = 26.0;
    t.control_height_xs = 22.0;
    t.control_height_lg = 34.0;
    t.control_padding_horizontal = 12.0;
    t.control_padding_horizontal_sm = 8.0;
    t.border_radius = 6.0;
    t.border_radius_xs = 2.0;
    t.border_radius_sm = 4.0;
    t.border_radius_lg = 8.0;
    t.border_radius_outer = 6.0;

    // ---- 动效：原版全部是 .15s ease ----
    t.motion_duration_fast = 0.15;
    t.motion_duration_mid = 0.15;
    t.motion_duration_slow = 0.15;
    t.opacity_loading = 0.45;
}

// ---- 供自绘控件按原版 CSS 变量取色 ----

/// `--bg`：内容区与输入框底色
pub fn bg() -> Hsla {
    theme::bg_container()
}

/// `--surface`：顶栏、导航、标签条、代码底
pub fn surface() -> Hsla {
    theme::with(|t| t.color_fill_tertiary)
}

/// `--surface-hover`
pub fn surface_hover() -> Hsla {
    theme::with(|t| t.color_fill_secondary)
}

/// `--accent-fg`：实色主色按钮 / 选中标签上的文字色
pub fn accent_fg() -> Hsla {
    theme::with(|t| t.color_text_light_solid)
}

/// `--error`
pub fn error() -> Hsla {
    theme::danger()
}

/// `--success`：成功态文字（原版 `.image-ok` 的绿字）
pub fn success() -> Hsla {
    theme::with(|t| t.color_success)
}

pub fn is_dark() -> bool {
    theme::with(|t| t.appearance == Appearance::Dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_palette_tints_translucent_surfaces() {
        // 深色下主色染底必须是半透明，否则整块蓝底会盖掉 #0d1117 的暗色基调
        assert_eq!(LIGHT.tint, 1.0);
        assert_eq!(DARK.tint, 0.15);
        assert_eq!(DARK.accent_fg, 0x0d1117);
        assert_eq!(LIGHT.accent_fg, 0xffffff);
    }

    #[test]
    fn tokens_match_original_css_variables() {
        let mut t = default_tokens();
        tune(&mut t, &LIGHT);
        assert_eq!(hex_to_u32(t.color_primary), 0x0969da);
        assert_eq!(hex_to_u32(t.color_border), 0xd0d7de);
        assert_eq!(hex_to_u32(t.color_bg_container), 0xffffff);
        assert_eq!(hex_to_u32(t.color_text_secondary), 0x656d76);
        assert_eq!(t.font_size, 13.0);
        assert_eq!(t.font_size_sm, 12.0);
        assert_eq!(t.border_radius, 6.0);

        let mut dark = default_tokens();
        tune(&mut dark, &DARK);
        assert_eq!(hex_to_u32(dark.color_primary), 0x58a6ff);
        assert_eq!(hex_to_u32(dark.color_bg_container), 0x0d1117);
        assert_eq!(hex_to_u32(dark.color_border), 0x30363d);
        assert_eq!(dark.color_text.a, 1.0);
    }

    fn default_tokens() -> Tokens {
        theme::derive(&Seed::default(), Appearance::Light)
    }

    fn hex_to_u32(color: Hsla) -> u32 {
        let rgb = color.to_rgb();
        (rgb.r * 255.0).round() as u32 * 0x10000
            + (rgb.g * 255.0).round() as u32 * 0x100
            + (rgb.b * 255.0).round() as u32
    }
}
