//! 截图标注：把原版 `CaptureOverlay.vue` 的 canvas 绘制搬到 `RgbaImage` 上。
//!
//! 形状坐标一律是「选区内逻辑像素」（原版 CSS px），`scale` 是图像像素 / 逻辑像素，
//! 这样原版写死的 12px 马赛克块、11px 序号半径、10px 箭头翼长都能原样沿用。

use ab_glyph::PxScale;
use image::{Rgba, RgbaImage};
use imageproc::drawing::{draw_text_mut, text_size};

use crate::watermark::system_font;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rect,
    Ellipse,
    Arrow,
    Pen,
    Highlight,
    Mosaic,
    Text,
    Number,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub tool: Tool,
    pub color: [u8; 3],
    /// 线宽（逻辑像素）
    pub width: f32,
    /// 点序列（逻辑像素）；矩形 / 椭圆 / 箭头 / 马赛克只用首尾两点
    pub pts: Vec<(f32, f32)>,
    /// 文字 / 序号的落笔点（逻辑像素）
    pub x: f32,
    pub y: f32,
    pub text: String,
    /// 文字字号（逻辑像素）
    pub size: f32,
    /// 序号标记的序号
    pub n: u32,
}

impl Shape {
    pub fn new(tool: Tool, color: [u8; 3], width: f32) -> Self {
        Self {
            tool,
            color,
            width,
            pts: Vec::new(),
            x: 0.0,
            y: 0.0,
            text: String::new(),
            size: 0.0,
            n: 0,
        }
    }
}

/// 一条标注栅格化后的图层，坐标与尺寸都是图像像素
pub struct Layer {
    pub x: u32,
    pub y: u32,
    pub pixels: RgbaImage,
}

/// 形状外接框夹到画布内；完全落在画布外返回 `None`
fn clipped_rect(
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
    canvas: (u32, u32),
) -> Option<(i32, i32, u32, u32)> {
    let x0 = min_x.floor().max(0.0) as i32;
    let y0 = min_y.floor().max(0.0) as i32;
    let x1 = max_x.ceil().min(canvas.0 as f32) as i32;
    let y1 = max_y.ceil().min(canvas.1 as f32) as i32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// 抗锯齿覆盖率缓冲：同一形状的多个图元取最大覆盖率，避免重叠处二次混色
struct Coverage {
    x0: i32,
    y0: i32,
    width: u32,
    height: u32,
    data: Vec<f32>,
}

impl Coverage {
    fn new(min_x: f32, min_y: f32, max_x: f32, max_y: f32, canvas: (u32, u32)) -> Option<Self> {
        let (x0, y0, width, height) = clipped_rect(min_x, min_y, max_x, max_y, canvas)?;
        Some(Self {
            x0,
            y0,
            width,
            height,
            data: vec![0.0; (width * height) as usize],
        })
    }

    fn put(&mut self, px: i32, py: i32, coverage: f32) {
        if px < self.x0 || py < self.y0 {
            return;
        }
        let ix = (px - self.x0) as u32;
        let iy = (py - self.y0) as u32;
        if ix >= self.width || iy >= self.height {
            return;
        }
        let index = (iy * self.width + ix) as usize;
        if coverage > self.data[index] {
            self.data[index] = coverage;
        }
    }
}

fn edge(distance: f32, half: f32) -> f32 {
    (half + 0.5 - distance).clamp(0.0, 1.0)
}

fn point_segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let length_squared = abx * abx + aby * aby;
    if length_squared <= f32::EPSILON {
        return ((p.0 - a.0).powi(2) + (p.1 - a.1).powi(2)).sqrt();
    }
    let t = (((p.0 - a.0) * abx + (p.1 - a.1) * aby) / length_squared).clamp(0.0, 1.0);
    let (cx, cy) = (a.0 + t * abx, a.1 + t * aby);
    ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt()
}

fn stroke_segment(coverage: &mut Coverage, a: (f32, f32), b: (f32, f32), half: f32) {
    let min_x = a.0.min(b.0) - half - 1.0;
    let max_x = a.0.max(b.0) + half + 1.0;
    let min_y = a.1.min(b.1) - half - 1.0;
    let max_y = a.1.max(b.1) + half + 1.0;
    for py in min_y.floor() as i32..=max_y.ceil() as i32 {
        for px in min_x.floor() as i32..=max_x.ceil() as i32 {
            let center = (px as f32 + 0.5, py as f32 + 0.5);
            coverage.put(px, py, edge(point_segment_distance(center, a, b), half));
        }
    }
}

/// 描边矩形：线宽以边线为中线，和 canvas `strokeRect` 一致
fn stroke_rect(coverage: &mut Coverage, x: f32, y: f32, width: f32, height: f32, half: f32) {
    let (cx, cy) = (x + width / 2.0, y + height / 2.0);
    let (hw, hh) = (width / 2.0, height / 2.0);
    for py in (y - half - 1.0).floor() as i32..=(y + height + half + 1.0).ceil() as i32 {
        for px in (x - half - 1.0).floor() as i32..=(x + width + half + 1.0).ceil() as i32 {
            let qx = (px as f32 + 0.5 - cx).abs() - hw;
            let qy = (py as f32 + 0.5 - cy).abs() - hh;
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let inside = qx.max(qy).min(0.0);
            coverage.put(px, py, edge((outside + inside).abs(), half));
        }
    }
}

/// 描边椭圆：用隐函数的一阶距离近似，足够抗锯齿
fn stroke_ellipse(coverage: &mut Coverage, cx: f32, cy: f32, rx: f32, ry: f32, half: f32) {
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    for py in (cy - ry - half - 1.0).floor() as i32..=(cy + ry + half + 1.0).ceil() as i32 {
        for px in (cx - rx - half - 1.0).floor() as i32..=(cx + rx + half + 1.0).ceil() as i32 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let value = (dx / rx).powi(2) + (dy / ry).powi(2) - 1.0;
            let gradient = ((2.0 * dx / (rx * rx)).powi(2) + (2.0 * dy / (ry * ry)).powi(2)).sqrt();
            let distance = if gradient > 1e-6 {
                value.abs() / gradient
            } else {
                value.abs() * rx.min(ry)
            };
            coverage.put(px, py, edge(distance, half));
        }
    }
}

fn fill_circle(coverage: &mut Coverage, cx: f32, cy: f32, radius: f32) {
    for py in (cy - radius - 1.0).floor() as i32..=(cy + radius + 1.0).ceil() as i32 {
        for px in (cx - radius - 1.0).floor() as i32..=(cx + radius + 1.0).ceil() as i32 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            coverage.put(
                px,
                py,
                (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0),
            );
        }
    }
}

fn layer_from_coverage(coverage: Coverage, color: [u8; 3], alpha: f32) -> Layer {
    let mut pixels = RgbaImage::from_pixel(coverage.width, coverage.height, Rgba([0, 0, 0, 0]));
    for (index, value) in coverage.data.iter().enumerate() {
        if *value <= 0.0 {
            continue;
        }
        let x = (index as u32) % coverage.width;
        let y = (index as u32) / coverage.width;
        let alpha = (value * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        pixels.put_pixel(x, y, Rgba([color[0], color[1], color[2], alpha]));
    }
    Layer {
        x: coverage.x0.max(0) as u32,
        y: coverage.y0.max(0) as u32,
        pixels,
    }
}

fn norm_rect(a: (f32, f32), b: (f32, f32)) -> (f32, f32, f32, f32) {
    (
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

/// 把一条标注栅格化成透明图层；`base` 只给马赛克取样用
pub fn raster(shape: &Shape, base: &RgbaImage, scale: f32) -> Option<Layer> {
    let canvas = (base.width(), base.height());
    let scale = if scale > 0.0 { scale } else { 1.0 };
    match shape.tool {
        Tool::Rect | Tool::Ellipse | Tool::Arrow | Tool::Pen | Tool::Highlight => {
            let stroke = shape.width.max(0.5) * scale;
            // 原版荧光笔：线宽 ×3 且 globalAlpha 0.35
            let (half, alpha) = if shape.tool == Tool::Highlight {
                (stroke * 3.0 / 2.0, 0.35)
            } else {
                (stroke / 2.0, 1.0)
            };
            let pts: Vec<(f32, f32)> = shape
                .pts
                .iter()
                .map(|point| (point.0 * scale, point.1 * scale))
                .collect();
            let first = *pts.first()?;
            let last = *pts.last()?;
            // 箭头两翼会伸出首尾两点之外，外接框得把它们算进去
            let mut tips = Vec::new();
            if shape.tool == Tool::Arrow {
                let length = (shape.width * 4.0).max(10.0) * scale;
                let angle = (last.1 - first.1).atan2(last.0 - first.0);
                for sign in [-1.0_f32, 1.0] {
                    let head = angle + sign * std::f32::consts::PI / 6.0;
                    tips.push((last.0 - length * head.cos(), last.1 - length * head.sin()));
                }
            }
            let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
            let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
            for point in pts.iter().chain(tips.iter()) {
                min_x = min_x.min(point.0);
                min_y = min_y.min(point.1);
                max_x = max_x.max(point.0);
                max_y = max_y.max(point.1);
            }
            let pad = half + 2.0;
            let mut coverage =
                Coverage::new(min_x - pad, min_y - pad, max_x + pad, max_y + pad, canvas)?;
            match shape.tool {
                Tool::Rect => {
                    let (x, y, width, height) = norm_rect(first, last);
                    stroke_rect(&mut coverage, x, y, width, height, half);
                }
                Tool::Ellipse => {
                    let (x, y, width, height) = norm_rect(first, last);
                    stroke_ellipse(
                        &mut coverage,
                        x + width / 2.0,
                        y + height / 2.0,
                        width / 2.0,
                        height / 2.0,
                        half,
                    );
                }
                Tool::Arrow => {
                    stroke_segment(&mut coverage, first, last, half);
                    for tip in &tips {
                        stroke_segment(&mut coverage, last, *tip, half);
                    }
                }
                Tool::Pen | Tool::Highlight => {
                    for pair in pts.windows(2) {
                        stroke_segment(&mut coverage, pair[0], pair[1], half);
                    }
                }
                Tool::Mosaic | Tool::Text | Tool::Number => {}
            }
            Some(layer_from_coverage(coverage, shape.color, alpha))
        }
        Tool::Number => {
            let radius = (shape.width * 2.0 + 6.0).max(11.0) * scale;
            let (cx, cy) = (shape.x * scale, shape.y * scale);
            let mut coverage = Coverage::new(
                cx - radius - 2.0,
                cy - radius - 2.0,
                cx + radius + 2.0,
                cy + radius + 2.0,
                canvas,
            )?;
            fill_circle(&mut coverage, cx, cy, radius);
            let mut layer = layer_from_coverage(coverage, shape.color, 1.0);
            if let Some(font) = system_font() {
                let font_scale = PxScale::from(((radius / scale) * 1.1).round().max(1.0) * scale);
                let label = shape.n.max(1).to_string();
                let (text_width, text_height) = text_size(font_scale, font, &label);
                let x = (cx - text_width as f32 / 2.0).round() as i32 - layer.x as i32;
                let y = (cy - text_height as f32 / 2.0).round() as i32 - layer.y as i32;
                draw_text_mut(
                    &mut layer.pixels,
                    Rgba([255, 255, 255, 255]),
                    x,
                    y,
                    font_scale,
                    font,
                    &label,
                );
            }
            Some(layer)
        }
        Tool::Text => {
            if shape.text.trim().is_empty() {
                return None;
            }
            let font = system_font()?;
            let font_scale = PxScale::from((shape.size.max(1.0) * scale).round().max(1.0));
            let (text_width, text_height) = text_size(font_scale, font, &shape.text);
            let origin_x = (shape.x * scale).floor();
            let origin_y = (shape.y * scale).floor();
            let coverage = Coverage::new(
                origin_x,
                origin_y,
                origin_x + text_width as f32 + 2.0,
                origin_y + text_height as f32 + 2.0,
                canvas,
            )?;
            let mut layer = layer_from_coverage(coverage, shape.color, 1.0);
            draw_text_mut(
                &mut layer.pixels,
                Rgba([shape.color[0], shape.color[1], shape.color[2], 255]),
                origin_x as i32 - layer.x as i32,
                origin_y as i32 - layer.y as i32,
                font_scale,
                font,
                &shape.text,
            );
            Some(layer)
        }
        Tool::Mosaic => {
            if shape.pts.len() < 2 {
                return None;
            }
            let first = (shape.pts[0].0 * scale, shape.pts[0].1 * scale);
            let last = (shape.pts[1].0 * scale, shape.pts[1].1 * scale);
            let (x, y, width, height) = norm_rect(first, last);
            let (x0, y0, layer_width, layer_height) =
                clipped_rect(x, y, x + width, y + height, canvas)?;
            if layer_width <= 1 || layer_height <= 1 {
                return None;
            }
            let block = (12.0 * scale).round().max(1.0) as u32;
            let mut pixels = RgbaImage::new(layer_width, layer_height);
            for by in (0..layer_height).step_by(block as usize) {
                for bx in (0..layer_width).step_by(block as usize) {
                    let cell_width = block.min(layer_width - bx);
                    let cell_height = block.min(layer_height - by);
                    let mut sum = [0u32; 4];
                    for yy in by..by + cell_height {
                        for xx in bx..bx + cell_width {
                            let pixel = base.get_pixel(x0 as u32 + xx, y0 as u32 + yy).0;
                            for channel in 0..4 {
                                sum[channel] += u32::from(pixel[channel]);
                            }
                        }
                    }
                    let count = cell_width * cell_height;
                    let color = Rgba([
                        (sum[0] / count) as u8,
                        (sum[1] / count) as u8,
                        (sum[2] / count) as u8,
                        (sum[3] / count) as u8,
                    ]);
                    for yy in by..by + cell_height {
                        for xx in bx..bx + cell_width {
                            pixels.put_pixel(xx, yy, color);
                        }
                    }
                }
            }
            Some(Layer {
                x: x0 as u32,
                y: y0 as u32,
                pixels,
            })
        }
    }
}

fn blend(destination: &mut RgbaImage, layer: &Layer) {
    for (lx, ly, pixel) in layer.pixels.enumerate_pixels() {
        let dx = layer.x + lx;
        let dy = layer.y + ly;
        if dx >= destination.width() || dy >= destination.height() {
            continue;
        }
        let source = pixel.0;
        if source[3] == 0 {
            continue;
        }
        let target = destination.get_pixel_mut(dx, dy);
        let source_alpha = f32::from(source[3]) / 255.0;
        let target_alpha = f32::from(target[3]) / 255.0;
        let out_alpha = source_alpha + target_alpha * (1.0 - source_alpha);
        if out_alpha <= 0.0 {
            continue;
        }
        for channel in 0..3 {
            let value = (f32::from(source[channel]) * source_alpha
                + f32::from(target[channel]) * target_alpha * (1.0 - source_alpha))
                / out_alpha;
            target[channel] = value.round().clamp(0.0, 255.0) as u8;
        }
        target[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// 底图 + 全部标注；预览用同一批图层叠出来，所见即所得
pub fn composite(base: &RgbaImage, shapes: &[Shape], scale: f32) -> RgbaImage {
    let mut output = base.clone();
    for shape in shapes {
        if let Some(layer) = raster(shape, base, scale) {
            blend(&mut output, &layer);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [255, 59, 48];

    fn canvas(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([10, 20, 30, 255]))
    }

    fn shape(tool: Tool, pts: &[(f32, f32)]) -> Shape {
        let mut shape = Shape::new(tool, RED, 2.0);
        shape.pts = pts.to_vec();
        shape
    }

    fn alpha_at(layer: &Layer, x: u32, y: u32) -> u8 {
        layer.pixels.get_pixel(x - layer.x, y - layer.y)[3]
    }

    #[test]
    fn rect_strokes_the_outline_and_leaves_the_interior_clean() {
        let base = canvas(40, 40);
        let layer = raster(
            &shape(Tool::Rect, &[(10.0, 10.0), (30.0, 30.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        assert!(alpha_at(&layer, 10, 20) > 200, "左边线应着色");
        assert!(alpha_at(&layer, 30, 20) > 200, "右边线应着色");
        assert_eq!(alpha_at(&layer, 20, 20), 0, "内部必须透明");
        assert_eq!(alpha_at(&layer, 20, 15), 0, "内部必须透明");
    }

    #[test]
    fn ellipse_only_covers_the_ring() {
        let base = canvas(40, 40);
        let layer = raster(
            &shape(Tool::Ellipse, &[(5.0, 5.0), (35.0, 35.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        assert!(alpha_at(&layer, 5, 20) > 200, "环上应着色");
        assert!(alpha_at(&layer, 20, 5) > 200, "环上应着色");
        assert_eq!(alpha_at(&layer, 20, 20), 0, "圆心必须透明");
        assert_eq!(alpha_at(&layer, 3, 3), 0, "环外必须透明");
    }

    #[test]
    fn arrow_adds_two_head_wings() {
        let base = canvas(60, 40);
        let layer = raster(
            &shape(Tool::Arrow, &[(10.0, 20.0), (40.0, 20.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        assert!(alpha_at(&layer, 25, 20) > 200, "箭杆应着色");
        // 翼长 max(10, 2×4)=10，±30° 落在 (40-8.66, 20∓5)
        assert!(alpha_at(&layer, 31, 15) > 0, "上翼应着色");
        assert!(alpha_at(&layer, 31, 25) > 0, "下翼应着色");
        assert_eq!(alpha_at(&layer, 25, 13), 0, "翼外必须透明");
    }

    #[test]
    fn pen_follows_the_polyline() {
        let base = canvas(40, 40);
        let layer = raster(
            &shape(Tool::Pen, &[(5.0, 5.0), (25.0, 5.0), (25.0, 25.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        assert!(alpha_at(&layer, 15, 5) > 200);
        assert!(alpha_at(&layer, 25, 15) > 200);
        assert_eq!(alpha_at(&layer, 15, 15), 0);
    }

    #[test]
    fn highlighter_is_three_times_wider_and_translucent() {
        let base = canvas(40, 40);
        let mut highlighter = shape(Tool::Highlight, &[(5.0, 20.0), (35.0, 20.0)]);
        highlighter.width = 4.0;
        let output = composite(&base, &[highlighter], 1.0);
        // 线宽 4×3=12，中心覆盖率 1 → 红色按 0.35 叠在底色上
        let center = output.get_pixel(20, 20).0;
        assert!(
            (85..=105).contains(&center[0]),
            "中心红通道应约为 96，实际 {}",
            center[0]
        );
        assert!(
            output.get_pixel(20, 25) != base.get_pixel(20, 25),
            "半宽 6px 内应着色"
        );
        assert_eq!(
            output.get_pixel(20, 30),
            base.get_pixel(20, 30),
            "笔迹之外不变"
        );
    }

    #[test]
    fn mosaic_averages_each_block() {
        let mut base = canvas(48, 24);
        for x in 0..48 {
            for y in 0..24 {
                base.put_pixel(x, y, Rgba([x as u8 * 5, 0, 0, 255]));
            }
        }
        let layer = raster(
            &shape(Tool::Mosaic, &[(0.0, 0.0), (48.0, 24.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        assert_eq!((layer.x, layer.y), (0, 0));
        assert_eq!(layer.pixels.dimensions(), (48, 24));
        let first = layer.pixels.get_pixel(0, 0).0;
        let same_block = layer.pixels.get_pixel(11, 11).0;
        assert_eq!(first, same_block, "同一 12px 块内必须同色");
        let next_block = layer.pixels.get_pixel(12, 0).0;
        assert_ne!(first, next_block, "相邻块应取不同均值");
        assert_eq!(layer.pixels.get_pixel(47, 23)[3], 255, "马赛克图层不透明");
    }

    #[test]
    fn number_badge_is_a_filled_disc() {
        let base = canvas(60, 60);
        let mut badge = Shape::new(Tool::Number, RED, 2.0);
        badge.x = 30.0;
        badge.y = 30.0;
        badge.n = 3;
        let output = composite(&base, &[badge], 1.0);
        // 半径 max(11, 2×2+6)=11
        let disc = output.get_pixel(30, 30).0;
        assert!(disc[3] == 255, "圆内应着色");
        assert_eq!(output.get_pixel(30, 46), base.get_pixel(30, 46), "圆外不变");
        if system_font().is_some() {
            let has_white = (20..40)
                .flat_map(|y| (20..40).map(move |x| (x, y)))
                .any(|(x, y)| {
                    let pixel = output.get_pixel(x, y).0;
                    pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200
                });
            assert!(has_white, "序号数字应是白字");
        }
    }

    #[test]
    fn text_layer_has_ink_when_a_font_exists() {
        let base = canvas(120, 40);
        let mut text = Shape::new(Tool::Text, RED, 4.0);
        text.x = 4.0;
        text.y = 4.0;
        text.size = 16.0;
        text.text = "glyph".into();
        let layer = raster(&text, &base, 1.0);
        match system_font() {
            Some(_) => {
                let layer = layer.expect("layer");
                assert!(
                    layer.pixels.pixels().any(|pixel| pixel[3] > 0),
                    "文字图层应有墨迹"
                );
            }
            None => assert!(layer.is_none(), "无字体时不出图层"),
        }
        text.text = "   ".into();
        assert!(raster(&text, &base, 1.0).is_none(), "空白文字直接丢弃");
    }

    #[test]
    fn composite_only_touches_the_shape() {
        let base = canvas(40, 40);
        let shapes = vec![shape(Tool::Rect, &[(10.0, 10.0), (30.0, 30.0)])];
        let output = composite(&base, &shapes, 1.0);
        assert_eq!(output.get_pixel(20, 20), base.get_pixel(20, 20));
        assert_eq!(output.get_pixel(0, 0), base.get_pixel(0, 0));
        assert_ne!(output.get_pixel(10, 20), base.get_pixel(10, 20));
    }

    #[test]
    fn scale_doubles_the_rasterised_geometry() {
        let base = canvas(80, 80);
        let single = raster(
            &shape(Tool::Rect, &[(10.0, 10.0), (30.0, 30.0)]),
            &base,
            1.0,
        )
        .expect("layer");
        let double = raster(
            &shape(Tool::Rect, &[(10.0, 10.0), (30.0, 30.0)]),
            &base,
            2.0,
        )
        .expect("layer");
        assert!(double.x >= single.x * 2, "2 倍缩放后原点应右移");
        assert!(
            double.pixels.width() >= 40 && double.pixels.width() > single.pixels.width(),
            "2 倍缩放后覆盖 40px 边长：{} vs {}",
            double.pixels.width(),
            single.pixels.width()
        );
        // 边线落在 20 / 60，圆心保持透明
        assert!(alpha_at(&double, 20, 40) > 200, "左边线应着色");
        assert!(alpha_at(&double, 60, 40) > 200, "右边线应着色");
        assert_eq!(alpha_at(&double, 40, 40), 0, "内部必须透明");
    }

    #[test]
    fn degenerate_shapes_are_dropped_or_clipped() {
        let base = canvas(20, 20);
        assert!(raster(&shape(Tool::Rect, &[]), &base, 1.0).is_none());
        assert!(raster(&shape(Tool::Mosaic, &[(5.0, 5.0)]), &base, 1.0).is_none());
        assert!(
            raster(&shape(Tool::Mosaic, &[(5.0, 5.0), (5.5, 5.5)]), &base, 1.0).is_none(),
            "1px 以内的马赛克区域不生成"
        );
        let outside = shape(Tool::Rect, &[(-30.0, -30.0), (-10.0, -10.0)]);
        assert!(raster(&outside, &base, 1.0).is_none(), "完全在画布外应丢弃");
        let crossing =
            raster(&shape(Tool::Rect, &[(-5.0, -5.0), (5.0, 5.0)]), &base, 1.0).expect("layer");
        assert_eq!((crossing.x, crossing.y), (0, 0), "越界图层夹到画布内");
        assert!(crossing.pixels.width() <= 20 && crossing.pixels.height() <= 20);
    }
}
