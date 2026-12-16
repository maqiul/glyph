//! 文字水印：把水印画到 `RgbaImage` 上，对应原版 ImageTool 的 canvas 绘制分支。

use std::sync::OnceLock;

use ab_glyph::{FontVec, PxScale};
use image::{Rgba, RgbaImage};
use imageproc::drawing::{draw_text_mut, text_size};

use crate::error::GlyphError;

/// 水印锚点。索引顺序与 UI 下拉一致，原版把 se/sw 画反了，这里按标签语义实现。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WmPos {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
    Center,
}

pub const POS_COUNT: usize = 5;

impl WmPos {
    pub fn from_index(index: usize) -> Self {
        match index {
            1 => Self::BottomLeft,
            2 => Self::TopRight,
            3 => Self::TopLeft,
            4 => Self::Center,
            _ => Self::BottomRight,
        }
    }
}

/// 字号按目标高度相对原图高度缩放，和原版 `wmSize * (h / naturalHeight)` 一致
pub fn scaled_font_size(base: u32, target_h: u32, source_h: u32) -> u32 {
    if source_h == 0 || target_h == 0 {
        return base.max(8);
    }
    ((base as f64 * target_h as f64 / source_h as f64).round() as u32).max(8)
}

/// 以左上角为基准的落笔点；越界时夹到画布内，保证文字不会被裁掉
pub fn watermark_origin(
    image_w: u32,
    image_h: u32,
    text_w: u32,
    text_h: u32,
    pad: u32,
    pos: WmPos,
) -> (i32, i32) {
    let pad = pad.min(image_w / 2).min(image_h / 2);
    let max_x = image_w.saturating_sub(text_w).min(image_w);
    let max_y = image_h.saturating_sub(text_h).min(image_h);
    let (x, y) = match pos {
        WmPos::BottomRight => (max_x.saturating_sub(pad), max_y.saturating_sub(pad)),
        WmPos::BottomLeft => (pad, max_y.saturating_sub(pad)),
        WmPos::TopRight => (max_x.saturating_sub(pad), pad),
        WmPos::TopLeft => (pad, pad),
        WmPos::Center => ((image_w - text_w.min(image_w)) / 2, (image_h - text_h) / 2),
    };
    (x.min(max_x) as i32, y.min(max_y) as i32)
}

const FONT_CANDIDATES: [(&str, u32); 10] = [
    ("C:\\Windows\\Fonts\\msyh.ttc", 0),
    ("C:\\Windows\\Fonts\\simhei.ttf", 0),
    ("C:\\Windows\\Fonts\\arial.ttf", 0),
    ("C:\\Windows\\Fonts\\segoeui.ttf", 0),
    // macOS：PingFang/Helvetica 是 CFF(OpenType) 集合，ab_glyph 只解析 TrueType(glyf) 轮廓，
    // 直接加载会失败；优先试 CJK 的 TrueType 集合（Hiragino/STHeiti），再退到拉丁 TrueType。
    ("/System/Library/Fonts/PingFang.ttc", 0),
    ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
    ("/System/Library/Fonts/STHeiti Medium.ttc", 0),
    ("/System/Library/Fonts/Supplemental/Arial.ttf", 0),
    ("/System/Library/Fonts/Supplemental/Verdana.ttf", 0),
    ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
];

/// 系统字体只解析一次；`FontVec` 内部是 `Arc`，可以放在静态里共享
pub(crate) fn system_font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        FONT_CANDIDATES.iter().find_map(|(path, index)| {
            let bytes = std::fs::read(path).ok()?;
            FontVec::try_from_vec_and_index(bytes, *index).ok()
        })
    })
    .as_ref()
}

/// 在 `image` 上叠加半透明白字水印（带一层淡阴影，对应原版的 shadowBlur）。
/// `opacity` 取 5..=100（百分比），文字为空时按原版语义直接返回不改动。
pub fn draw(
    image: &mut RgbaImage,
    text: &str,
    base_size: u32,
    source_h: u32,
    opacity: u8,
    pos: WmPos,
) -> Result<(), GlyphError> {
    if text.is_empty() || image.width() == 0 || image.height() == 0 {
        return Ok(());
    }
    let font = system_font().ok_or_else(|| GlyphError::NotFound("system font".to_string()))?;
    let size = scaled_font_size(base_size, image.height(), source_h);
    let scale = PxScale::from(size as f32);
    let (tw, th) = text_size(scale, font, text);
    let pad = (size as f64 * 0.8).round() as u32;
    let (x, y) = watermark_origin(image.width(), image.height(), tw, th, pad, pos);
    let opacity = (opacity.clamp(5, 100) as f32 / 100.0) * 255.0;
    let shadow = (opacity * 0.6).round() as u8;
    let offset = (size / 6).max(1) as i32;
    draw_text_mut(
        image,
        Rgba([0, 0, 0, shadow]),
        x + offset,
        y + offset,
        scale,
        font,
        text,
    );
    draw_text_mut(
        image,
        Rgba([255, 255, 255, opacity as u8]),
        x,
        y,
        scale,
        font,
        text,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]))
    }

    #[test]
    fn font_size_tracks_target_height() {
        assert_eq!(scaled_font_size(24, 500, 500), 24);
        assert_eq!(scaled_font_size(24, 250, 500), 12);
        assert_eq!(scaled_font_size(24, 1000, 500), 48);
        // 下限 8，和原版 Math.max(8, …) 一致
        assert_eq!(scaled_font_size(24, 10, 500), 8);
        // 未知原图高度时退化成原始字号
        assert_eq!(scaled_font_size(24, 100, 0), 24);
    }

    #[test]
    fn origin_matches_label() {
        // 100×60 画布、40×20 文字、pad 10
        assert_eq!(
            watermark_origin(100, 60, 40, 20, 10, WmPos::BottomRight),
            (50, 30)
        );
        assert_eq!(
            watermark_origin(100, 60, 40, 20, 10, WmPos::BottomLeft),
            (10, 30)
        );
        assert_eq!(
            watermark_origin(100, 60, 40, 20, 10, WmPos::TopRight),
            (50, 10)
        );
        assert_eq!(
            watermark_origin(100, 60, 40, 20, 10, WmPos::TopLeft),
            (10, 10)
        );
        assert_eq!(
            watermark_origin(100, 60, 40, 20, 10, WmPos::Center),
            (30, 20)
        );
    }

    #[test]
    fn origin_clamps_oversized_text() {
        // 文字比画布还宽时贴左，不出现负坐标
        let (x, y) = watermark_origin(50, 50, 200, 20, 10, WmPos::BottomRight);
        assert!(x >= 0);
        assert!(y >= 0);
        assert!(y <= 40);
    }

    #[test]
    fn position_matrix_paints_expected_corner() {
        let lit = |image: &RgbaImage, x0: u32, x1: u32, y0: u32, y1: u32| {
            (x0..x1).any(|x| {
                (y0..y1).any(|y| {
                    let p = image.get_pixel(x, y).0;
                    p[0].saturating_add(p[1]).saturating_add(p[2]) > 60
                })
            })
        };
        let cases = [
            (WmPos::BottomRight, "right", "bottom"),
            (WmPos::BottomLeft, "left", "bottom"),
            (WmPos::TopRight, "right", "top"),
            (WmPos::TopLeft, "left", "top"),
        ];
        for (pos, side, vert) in cases {
            let mut image = canvas(400, 300);
            draw(&mut image, "ABC", 60, 300, 100, pos).unwrap();
            let left = lit(&image, 0, 200, 0, 300);
            let right = lit(&image, 200, 400, 0, 300);
            let top = lit(&image, 0, 400, 0, 150);
            let bottom = lit(&image, 0, 400, 150, 300);
            assert!(right || top || bottom, "{pos:?} painted nothing");
            assert!(
                if side == "right" { right } else { left },
                "{pos:?} horizontal side should be {side}"
            );
            assert!(
                if vert == "top" { top } else { bottom },
                "{pos:?} vertical side should be {vert}"
            );
        }
    }

    #[test]
    fn center_is_balanced() {
        let mut image = canvas(400, 300);
        draw(&mut image, "M", 80, 300, 100, WmPos::Center).unwrap();
        let lit = |x0: u32, x1: u32, y0: u32, y1: u32| {
            (x0..x1).any(|x| {
                (y0..y1).any(|y| {
                    let p = image.get_pixel(x, y).0;
                    p[0].saturating_add(p[1]).saturating_add(p[2]) > 60
                })
            })
        };
        assert!(lit(150, 250, 100, 200), "center glyph missing");
    }

    #[test]
    fn opacity_scales_brightness() {
        let mut faint = canvas(400, 300);
        let mut solid = canvas(400, 300);
        draw(&mut faint, "A", 60, 300, 5, WmPos::Center).unwrap();
        draw(&mut solid, "A", 60, 300, 100, WmPos::Center).unwrap();
        let brightest = |image: &RgbaImage| {
            image
                .pixels()
                .map(|p| p.0[0].max(p.0[1]).max(p.0[2]))
                .max()
                .unwrap_or(0)
        };
        assert_eq!(brightest(&solid), 255);
        assert!(brightest(&faint) < 80, "faint {}", brightest(&faint));
    }

    #[test]
    fn empty_text_is_a_noop() {
        let before = canvas(60, 60);
        let mut after = before.clone();
        draw(&mut after, "", 20, 60, 100, WmPos::Center).unwrap();
        assert_eq!(after, before);
    }

    #[test]
    fn index_round_trip() {
        let got: Vec<WmPos> = (0..POS_COUNT).map(WmPos::from_index).collect();
        assert_eq!(
            got,
            vec![
                WmPos::BottomRight,
                WmPos::BottomLeft,
                WmPos::TopRight,
                WmPos::TopLeft,
                WmPos::Center
            ]
        );
        assert_eq!(WmPos::from_index(99), WmPos::BottomRight);
    }
}
