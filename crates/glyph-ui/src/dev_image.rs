//! 开发者工具里的图片算法：二维码解码、图片转 ICO、图片转 SVG。
//!
//! 全部是纯函数，逐条对齐原版 `DevTool.vue` 的 JS 实现（中位切分量化、轮廓提取、
//! RDP 简化、ICO 容器字节布局），因此可以脱离界面做矩阵测试。

use image::{
    DynamicImage, GenericImageView, GrayImage, ImageEncoder, Rgba, RgbaImage,
    imageops::{self, FilterType},
};

/// 原版 `iconSizes` 的默认档位
pub const DEFAULT_ICON_SIZES: [u32; 6] = [16, 32, 48, 64, 128, 256];
/// 原版 `doIcon` 里 `n >= 16 && n <= 256` 的取值范围
const SIZE_MIN: u32 = 16;
const SIZE_MAX: u32 = 256;
/// 原版 `vectorize` 的 `minArea = 3`
const MIN_POLY_AREA: f64 = 3.0;
/// 原版 `Math.max(1, Math.min(24, colorCount))`
const COLOR_MAX: usize = 24;
/// 预览图最长边：矢量化结果只有几十像素，直接放大预览会糊
const PREVIEW_MAX: u32 = 512;

/// 一种量化色对应的一组简化多边形（SVG 的一个 path 图层）
type Layer = (Rgba<u8>, Vec<Vec<[i64; 2]>>);

/// 原版 `doIcon` 里的尺寸解析：逗号分隔、取 16..=256、去重保序，全空则用默认档位
pub fn parse_sizes(text: &str) -> Vec<u32> {
    let mut sizes: Vec<u32> = Vec::new();
    for part in text.split(',') {
        let Some(value) = part.trim().parse::<u32>().ok() else {
            continue;
        };
        if (SIZE_MIN..=SIZE_MAX).contains(&value) && !sizes.contains(&value) {
            sizes.push(value);
        }
    }
    if sizes.is_empty() {
        DEFAULT_ICON_SIZES.to_vec()
    } else {
        sizes
    }
}

/// 原版 `buildIco`：`ICONDIR` + 每图 16 字节 `ICONDIRENTTRY`，条目直接指向内嵌 PNG
pub fn build_ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let count = images.len();
    let header_size = 6 + count * 16;
    let mut out = vec![0u8; header_size];
    out[2..4].copy_from_slice(&1u16.to_le_bytes()); // type = icon
    out[4..6].copy_from_slice(&(count as u16).to_le_bytes());
    let mut offset = header_size;
    let mut p = 6;
    for (size, data) in images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out[p] = dim;
        out[p + 1] = dim;
        out[p + 4..p + 6].copy_from_slice(&1u16.to_le_bytes()); // planes
        out[p + 6..p + 8].copy_from_slice(&32u16.to_le_bytes()); // bit count
        out[p + 8..p + 12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        out[p + 12..p + 16].copy_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
        p += 16;
    }
    for (_, data) in images {
        out.extend_from_slice(data);
    }
    out
}

/// 原版 `doIcon` 的画布部分：等比缩放到 `s` 内、居中贴到透明方图，再编码成 PNG
pub fn icon_entries(src: &DynamicImage, sizes: &[u32]) -> Vec<(u32, Vec<u8>)> {
    let base = src.to_rgba8();
    let (nat_w, nat_h) = base.dimensions();
    if nat_w == 0 || nat_h == 0 {
        return Vec::new();
    }
    let mut images = Vec::new();
    for size in sizes {
        let side = *size;
        // 原版没有把 scale 夹到 1，小图会被放大，这里保持一致
        let scale = (side as f64 / nat_w as f64).min(side as f64 / nat_h as f64);
        let width = ((nat_w as f64 * scale).round() as u32).max(1).min(side);
        let height = ((nat_h as f64 * scale).round() as u32).max(1).min(side);
        let resized = imageops::resize(&base, width, height, FilterType::Lanczos3);
        let mut canvas = RgbaImage::from_pixel(side, side, Rgba([0, 0, 0, 0]));
        let x = ((side - width) / 2) as i64;
        let y = ((side - height) / 2) as i64;
        imageops::overlay(&mut canvas, &resized, x, y);
        let mut png = Vec::new();
        if image::codecs::png::PngEncoder::new(&mut png)
            .write_image(canvas.as_raw(), side, side, image::ExtendedColorType::Rgba8)
            .is_err()
        {
            continue;
        }
        images.push((side, png));
    }
    images
}

/// 原版 `onQrFile` 里的 jsQR：拿灰度图找网格再解码。
/// rqrr 对小图不如 jsQR 敏感，所以按 1x / 2x / 4x 逐级放大重试。
pub fn decode_qr(img: &DynamicImage) -> Option<String> {
    let luma = img.to_luma8();
    for scale in [1u32, 2, 4] {
        let source = if scale == 1 {
            luma.clone()
        } else {
            imageops::resize(
                &luma,
                luma.width() * scale,
                luma.height() * scale,
                FilterType::CatmullRom,
            )
        };
        if let Some(text) = decode_luma(&source) {
            return Some(text);
        }
    }
    None
}

fn decode_luma(luma: &GrayImage) -> Option<String> {
    let mut prepared = rqrr::PreparedImage::prepare(luma.clone());
    for grid in prepared.detect_grids() {
        if let Ok((_, text)) = grid.decode()
            && !text.is_empty()
        {
            return Some(text);
        }
    }
    None
}

/// 原版 `vectorize`：只要 SVG 源码，生产路径用 `vectorize_with_preview`
#[cfg(test)]
pub fn vectorize(
    img: &DynamicImage,
    max_dim: u32,
    color_count: usize,
    eps: f64,
) -> Result<String, String> {
    vectorize_with_preview(img, max_dim, color_count, eps).map(|(code, _)| code)
}

/// 同上，另外把结果按 even-odd 光栅化一张预览图（原版靠浏览器渲染 `data:` SVG）
pub fn vectorize_with_preview(
    img: &DynamicImage,
    max_dim: u32,
    color_count: usize,
    eps: f64,
) -> Result<(String, RgbaImage), String> {
    let (nat_w, nat_h) = img.dimensions();
    if nat_w == 0 || nat_h == 0 {
        return Err("empty".into());
    }
    let scale = 1.0f64.min(max_dim as f64 / nat_w.max(nat_h) as f64);
    let width = ((nat_w as f64 * scale).round() as u32).max(1);
    let height = ((nat_h as f64 * scale).round() as u32).max(1);
    let rgba = imageops::resize(&img.to_rgba8(), width, height, FilterType::Lanczos3);
    let total = (width as usize) * (height as usize);
    let mut samples: Vec<[u8; 3]> = Vec::with_capacity(total);
    let mut opaque = vec![false; total];
    for (index, pixel) in rgba.pixels().enumerate().take(total) {
        if pixel[3] < 128 {
            continue;
        }
        opaque[index] = true;
        samples.push([pixel[0], pixel[1], pixel[2]]);
    }
    if samples.is_empty() {
        return Err("empty".into());
    }
    let palette = quantize(&samples, color_count.clamp(1, COLOR_MAX));
    let mut labels = vec![-1i16; total];
    for (index, pixel) in rgba.pixels().enumerate().take(total) {
        if opaque[index] {
            labels[index] = nearest(&palette, [pixel[0], pixel[1], pixel[2]]) as i16;
        }
    }
    let mut paths = String::new();
    let mut layers: Vec<Layer> = Vec::new();
    for (color, rgb) in palette.iter().enumerate() {
        let mut mask = vec![0u8; total];
        for (index, label) in labels.iter().enumerate() {
            if *label == color as i16 {
                mask[index] = 1;
            }
        }
        let mut d = String::new();
        let mut polys: Vec<Vec<[i64; 2]>> = Vec::new();
        for loop_pts in extract_loops(&mask, width as usize, height as usize) {
            let simp = rdp(&loop_pts, eps);
            if simp.len() < 3 || poly_area(&simp) < MIN_POLY_AREA {
                continue;
            }
            d.push('M');
            for (index, point) in simp.iter().enumerate() {
                if index > 0 {
                    d.push('L');
                }
                d.push_str(&format!("{} {}", point[0], point[1]));
            }
            d.push('Z');
            polys.push(simp);
        }
        if !d.is_empty() {
            paths.push_str(&format!(
                "<path fill=\"rgb({},{},{})\" fill-rule=\"evenodd\" d=\"{d}\"/>",
                rgb[0], rgb[1], rgb[2]
            ));
            layers.push((Rgba([rgb[0], rgb[1], rgb[2], 255]), polys));
        }
    }
    let preview = rasterize(&layers, width, height);
    Ok((
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" width=\"{width}\" height=\"{height}\">{paths}</svg>"
        ),
        preview,
    ))
}

/// 按 even-odd 扫描线填充，等价于浏览器画 `fill-rule="evenodd"` 的结果。
/// 低分辨率矢量化结果直接放大预览会糊，这里先按整数倍放大再填充
fn rasterize(layers: &[Layer], width: u32, height: u32) -> RgbaImage {
    let factor = (PREVIEW_MAX / width.max(height).max(1)).max(1);
    let out_w = width * factor;
    let out_h = height * factor;
    let mut canvas = RgbaImage::from_pixel(out_w, out_h, Rgba([0, 0, 0, 0]));
    for (color, polys) in layers {
        let mut crossings: Vec<Vec<f64>> = vec![Vec::new(); out_h as usize];
        for poly in polys {
            for i in 0..poly.len() {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                let (ax, ay) = (a[0] as f64 * factor as f64, a[1] as f64 * factor as f64);
                let (bx, by) = (b[0] as f64 * factor as f64, b[1] as f64 * factor as f64);
                if ay == by {
                    continue;
                }
                let (top, bottom) = if ay < by { (ay, by) } else { (by, ay) };
                let start = top.ceil() as usize;
                let end = (bottom.ceil() as usize).min(out_h as usize);
                for (offset, list) in crossings[start..end].iter_mut().enumerate() {
                    let y = (start + offset) as f64 + 0.5;
                    if y < top || y >= bottom {
                        continue;
                    }
                    let t = (y - ay) / (by - ay);
                    list.push(ax + t * (bx - ax));
                }
            }
        }
        for (row, list) in crossings.into_iter().enumerate() {
            if list.len() < 2 {
                continue;
            }
            let mut list = list;
            list.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in list.chunks(2) {
                if pair.len() < 2 {
                    continue;
                }
                let from = pair[0].ceil().max(0.0) as u32;
                let to = (pair[1].floor() as u32).min(out_w.saturating_sub(1));
                for x in from..=to {
                    canvas.put_pixel(x, row as u32, *color);
                }
            }
        }
    }
    canvas
}

fn nearest(palette: &[[u8; 3]], rgb: [u8; 3]) -> usize {
    let mut best = 0usize;
    let mut best_dist = f64::INFINITY;
    for (index, p) in palette.iter().enumerate() {
        let dr = rgb[0] as f64 - p[0] as f64;
        let dg = rgb[1] as f64 - p[1] as f64;
        let db = rgb[2] as f64 - p[2] as f64;
        let dist = dr * dr + dg * dg + db * db;
        if dist < best_dist {
            best_dist = dist;
            best = index;
        }
    }
    best
}

/// 原版 `quantize`：反复挑“色差最大”的盒子，按最长通道排序后从中间劈开
fn quantize(pixels: &[[u8; 3]], k: usize) -> Vec<[u8; 3]> {
    if pixels.is_empty() {
        return Vec::new();
    }
    let mut boxes: Vec<Vec<[u8; 3]>> = vec![pixels.to_vec()];
    while boxes.len() < k {
        let mut target = None;
        let mut best = -1f64;
        for (index, b) in boxes.iter().enumerate() {
            if b.len() < 2 {
                continue;
            }
            let range = box_range(b);
            if range > best {
                best = range;
                target = Some(index);
            }
        }
        let Some(index) = target else { break };
        let mut b = boxes.remove(index);
        let channel = longest_channel(&b);
        // 稳定排序，和 JS 的 Array.sort 一致
        b.sort_by_key(|p| p[channel]);
        let mid = b.len() / 2;
        let high = b.split_off(mid);
        boxes.push(b);
        boxes.push(high);
    }
    boxes
        .into_iter()
        .filter(|b| !b.is_empty())
        .map(|b| avg_color(&b))
        .collect()
}

fn bounds(box_: &[[u8; 3]]) -> ([u8; 3], [u8; 3]) {
    let mut lo = [255u8; 3];
    let mut hi = [0u8; 3];
    for p in box_ {
        for c in 0..3 {
            lo[c] = lo[c].min(p[c]);
            hi[c] = hi[c].max(p[c]);
        }
    }
    (lo, hi)
}

fn box_range(box_: &[[u8; 3]]) -> f64 {
    let (lo, hi) = bounds(box_);
    let dr = hi[0] as i32 - lo[0] as i32;
    let dg = hi[1] as i32 - lo[1] as i32;
    let db = hi[2] as i32 - lo[2] as i32;
    dr.max(dg).max(db) as f64
}

fn longest_channel(box_: &[[u8; 3]]) -> usize {
    let (lo, hi) = bounds(box_);
    let dr = hi[0] as i32 - lo[0] as i32;
    let dg = hi[1] as i32 - lo[1] as i32;
    let db = hi[2] as i32 - lo[2] as i32;
    if dr >= dg && dr >= db {
        0
    } else if dg >= db {
        1
    } else {
        2
    }
}

fn avg_color(box_: &[[u8; 3]]) -> [u8; 3] {
    let mut sum = [0u64; 3];
    for p in box_ {
        for c in 0..3 {
            sum[c] += p[c] as u64;
        }
    }
    let n = box_.len().max(1) as u64;
    // JS 的 Math.round 与 Rust 的 round 对正数都是四舍五入
    [0, 1, 2].map(|c| ((sum[c] as f64 / n as f64).round()) as u8)
}

/// 原版 `extractLoops`：把每个占用格的四条外边按上右下左连成闭合环
fn extract_loops(mask: &[u8], w: usize, h: usize) -> Vec<Vec<[i64; 2]>> {
    let on = |x: i64, y: i64| -> bool {
        x >= 0
            && y >= 0
            && (x as usize) < w
            && (y as usize) < h
            && mask[y as usize * w + x as usize] == 1
    };
    let mut edges: Vec<[i64; 4]> = Vec::new();
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            if !on(x, y) {
                continue;
            }
            if !on(x, y - 1) {
                edges.push([x, y, x + 1, y]);
            }
            if !on(x + 1, y) {
                edges.push([x + 1, y, x + 1, y + 1]);
            }
            if !on(x, y + 1) {
                edges.push([x + 1, y + 1, x, y + 1]);
            }
            if !on(x - 1, y) {
                edges.push([x, y + 1, x, y]);
            }
        }
    }
    let mut starts: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::new();
    for (index, e) in edges.iter().enumerate() {
        starts.entry((e[0], e[1])).or_default().push(index);
    }
    let mut used = vec![false; edges.len()];
    let mut loops = Vec::new();
    for i in 0..edges.len() {
        if used[i] {
            continue;
        }
        let start = edges[i];
        let mut loop_pts: Vec<[i64; 2]> = Vec::new();
        let mut cur = Some(i);
        while let Some(index) = cur {
            let e = edges[index];
            used[index] = true;
            loop_pts.push([e[0], e[1]]);
            if (e[2], e[3]) == (start[0], start[1]) {
                break;
            }
            cur = starts
                .get(&(e[2], e[3]))
                .and_then(|list| list.iter().copied().find(|j| !used[*j]));
        }
        if loop_pts.len() > 2 {
            loops.push(loop_pts);
        }
    }
    loops
}

/// 原版 `rdp`：栈式 Ramer–Douglas–Peucker，`maxD > eps` 才保留
fn rdp(pts: &[[i64; 2]], eps: f64) -> Vec<[i64; 2]> {
    let n = pts.len();
    if n < 3 || eps <= 0.0 {
        return pts.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((s, e)) = stack.pop() {
        let (x1, y1) = (pts[s][0] as f64, pts[s][1] as f64);
        let dx = pts[e][0] as f64 - x1;
        let dy = pts[e][1] as f64 - y1;
        let len2 = dx * dx + dy * dy;
        let mut max_d = -1f64;
        let mut idx = 0usize;
        for (offset, p) in pts[(s + 1)..e].iter().enumerate() {
            let i = s + 1 + offset;
            let px = p[0] as f64;
            let py = p[1] as f64;
            let d = if len2 == 0.0 {
                ((px - x1).powi(2) + (py - y1).powi(2)).sqrt()
            } else {
                let t = ((px - x1) * dx + (py - y1) * dy) / len2;
                let tc = t.clamp(0.0, 1.0);
                ((px - (x1 + tc * dx)).powi(2) + (py - (y1 + tc * dy)).powi(2)).sqrt()
            };
            if d > max_d {
                max_d = d;
                idx = i;
            }
        }
        if max_d > eps && idx > 0 {
            keep[idx] = true;
            stack.push((s, idx));
            stack.push((idx, e));
        }
    }
    pts.iter()
        .enumerate()
        .filter(|(i, _)| keep[*i])
        .map(|(_, p)| *p)
        .collect()
}

/// 原版 `polyArea`：鞋带公式取绝对值
fn poly_area(pts: &[[i64; 2]]) -> f64 {
    let mut a = 0f64;
    for i in 0..pts.len() {
        let p = pts[i];
        let q = pts[(i + 1) % pts.len()];
        a += p[0] as f64 * q[1] as f64 - q[0] as f64 * p[1] as f64;
    }
    a.abs() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(color: Rgba<u8>, w: u32, h: u32) -> DynamicImage {
        DynamicImage::from(RgbaImage::from_pixel(w, h, color))
    }

    #[test]
    fn parse_sizes_matrix() {
        assert_eq!(parse_sizes(""), DEFAULT_ICON_SIZES.to_vec());
        assert_eq!(parse_sizes("32"), vec![32]);
        assert_eq!(parse_sizes(" 16 , 48 "), vec![16, 48]);
        // 越界与非法值被丢弃，全非法时回落到默认档位
        assert_eq!(parse_sizes("8,300,abc"), DEFAULT_ICON_SIZES.to_vec());
        // 去重保序，边界 16/256 有效
        assert_eq!(parse_sizes("256,16,256"), vec![256, 16]);
    }

    #[test]
    fn ico_header_matches_legacy_layout() {
        let a: Vec<u8> = vec![1, 2, 3];
        let b: Vec<u8> = vec![4, 5];
        let ico = build_ico(&[(16, a.clone()), (256, b.clone())]);
        assert_eq!(&ico[0..2], &0u16.to_le_bytes());
        assert_eq!(&ico[2..4], &1u16.to_le_bytes());
        assert_eq!(&ico[4..6], &2u16.to_le_bytes());
        // 第一条目：16x16、planes=1、bitCount=32、长度 3、偏移 6+32=38
        assert_eq!(ico[6], 16);
        assert_eq!(ico[7], 16);
        assert_eq!(&ico[10..12], &1u16.to_le_bytes());
        assert_eq!(&ico[12..14], &32u16.to_le_bytes());
        assert_eq!(&ico[14..18], &3u32.to_le_bytes());
        assert_eq!(&ico[18..22], &38u32.to_le_bytes());
        // 256 在容器里记 0；第二条目长度 2，偏移 = 38 + 第一块 PNG 的 3 字节
        assert_eq!(ico[22], 0);
        assert_eq!(ico[23], 0);
        assert_eq!(&ico[30..34], &2u32.to_le_bytes());
        assert_eq!(&ico[34..38], &41u32.to_le_bytes());
        assert_eq!(&ico[38..41], &[1, 2, 3]);
        assert_eq!(&ico[41..43], &[4, 5]);
        assert_eq!(ico.len(), 43);
    }

    #[test]
    fn icon_entries_are_square_pngs() {
        let src = solid(Rgba([10, 20, 30, 255]), 200, 100);
        let entries = icon_entries(&src, &[16, 32, 256]);
        assert_eq!(entries.len(), 3);
        for (size, png) in &entries {
            assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
            let back = image::load_from_memory(png).unwrap();
            assert_eq!(back.dimensions(), (*size, *size));
        }
        // 小图允许被放大（与原版 drawImage 一致）
        let up = icon_entries(&solid(Rgba([0, 0, 0, 255]), 8, 8), &[64]);
        assert_eq!(up.len(), 1);
    }

    #[test]
    fn quantize_splits_by_longest_channel() {
        let pixels = vec![[0u8, 0, 0], [10, 0, 0], [200, 0, 0], [255, 0, 0]];
        let palette = quantize(&pixels, 2);
        assert_eq!(palette.len(), 2);
        // 红通道跨度最大，劈开后是暗红与亮红两组均值
        assert_eq!(palette, vec![[5, 0, 0], [228, 0, 0]]);
        // k 大于像素数时不会死循环，全同色只产出一组
        assert_eq!(quantize(&[[7, 7, 7]], 8), vec![[7, 7, 7]]);
        assert_eq!(quantize(&[], 4), Vec::<[u8; 3]>::new());
    }

    #[test]
    fn extract_loops_single_cell_has_four_edges() {
        let mask = vec![1u8];
        let loops = extract_loops(&mask, 1, 1);
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0], vec![[0, 0], [1, 0], [1, 1], [0, 1]]);
        // 2x1 的长条外轮廓是 6 个折点（中间那条边属于内部，不产生边界）
        let mask = vec![1u8, 1];
        let loops = extract_loops(&mask, 2, 1);
        assert_eq!(
            loops,
            vec![vec![[0, 0], [1, 0], [2, 0], [2, 1], [1, 1], [0, 1]]]
        );
    }

    #[test]
    fn rdp_matrix() {
        let line: Vec<[i64; 2]> = (0..10).map(|i| [i, 0]).collect();
        assert_eq!(rdp(&line, 1.0), vec![[0, 0], [9, 0]]);
        // eps<=0 或点数不足时原样返回
        assert_eq!(rdp(&line, 0.0), line);
        let tri = vec![[0i64, 0], [5, 5], [10, 0]];
        assert_eq!(rdp(&tri, 1.0), tri);
    }

    #[test]
    fn poly_area_matrix() {
        assert_eq!(poly_area(&[[0, 0], [4, 0], [4, 3], [0, 3]]), 12.0);
        // 反向环绕同样取绝对值
        assert_eq!(poly_area(&[[0, 3], [4, 3], [4, 0], [0, 0]]), 12.0);
    }

    #[test]
    fn vectorize_two_band_image() {
        let mut img = RgbaImage::from_pixel(20, 10, Rgba([255, 255, 255, 255]));
        for x in 0..10 {
            for y in 0..10 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let svg = vectorize(&DynamicImage::from(img), 128, 2, 1.0).unwrap();
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 10\""));
        assert!(svg.ends_with("</svg>"));
        assert_eq!(svg.matches("<path ").count(), 2);
        assert!(svg.contains("fill-rule=\"evenodd\""));
        // 全透明图按原版一样报错
        let clear = solid(Rgba([0, 0, 0, 0]), 8, 8);
        assert_eq!(vectorize(&clear, 64, 4, 1.0), Err("empty".into()));
    }

    #[test]
    fn rasterize_uses_even_odd() {
        let outer = vec![[0i64, 0], [6, 0], [6, 6], [0, 6]];
        let hole = vec![[2, 2], [4, 2], [4, 4], [2, 4]];
        let layers = vec![(Rgba([9u8, 9, 9, 255]), vec![outer, hole])];
        let img = rasterize(&layers, 6, 6);
        let factor = (PREVIEW_MAX / 6).max(1);
        assert_eq!(img.width(), 6 * factor);
        // 外圈内、洞外被填充；洞心保持透明
        assert_eq!(img.get_pixel(factor / 2, factor / 2).0[3], 255);
        assert_eq!(img.get_pixel(3 * factor, 3 * factor).0[3], 0);
    }

    #[test]
    fn vectorize_downscales_to_max_dim() {
        let src = solid(Rgba([1, 2, 3, 255]), 400, 200);
        let svg = vectorize(&src, 100, 1, 1.0).unwrap();
        assert!(svg.contains("viewBox=\"0 0 100 50\""));
        // 小于 max_dim 时不放大（scale 夹在 1）
        let svg = vectorize(&solid(Rgba([1, 2, 3, 255]), 10, 4), 100, 1, 1.0).unwrap();
        assert!(svg.contains("viewBox=\"0 0 10 4\""));
    }

    #[test]
    fn decode_qr_round_trip() {
        use image::Luma;
        use qrcode::{EcLevel, QrCode, render::Renderer};

        let text = "https://glyph.dev/开发者工具";
        let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M).unwrap();
        let colors = code.to_colors();
        let image = Renderer::<Luma<u8>>::new(&colors, code.width(), 4)
            .module_dimensions(6, 6)
            .build();
        assert_eq!(decode_qr(&DynamicImage::from(image)).as_deref(), Some(text));
    }

    #[test]
    fn decode_qr_returns_none_without_code() {
        assert_eq!(decode_qr(&solid(Rgba([255, 255, 255, 255]), 64, 64)), None);
    }
}
