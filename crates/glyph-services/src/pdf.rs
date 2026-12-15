//! PDF 操作模块（基于 lopdf，纯 Rust）
//!
//! 提供：合并 / 拆分 / 旋转 / 删页 / 提取页 / 图片互转，以及页面整理 / 压缩 /
//! 水印 / 页码 / 裁剪 / 解密（解锁）/ 加密（AES-128）/ 转 Markdown / 修复 / 对比。
//! 注意：lopdf 无现成 merge，合并用 renumber + 重建页树实现，输出建议实测校验。

use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::error::GlyphError;

fn e<E: std::fmt::Debug>(x: E) -> GlyphError {
    GlyphError::Internal(format!("{x:?}"))
}

fn parse_pages(s: &str) -> Vec<u32> {
    s.split(',')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse::<u32>().ok())
        .collect()
}

/// 合并多个 PDF → out
pub fn merge(paths: &[String], out: &Path) -> Result<(), GlyphError> {
    if paths.is_empty() {
        return Err(GlyphError::Internal("没有要合并的文件".into()));
    }
    let mut merged = Document::with_version("1.5");
    let mut all_pages: Vec<ObjectId> = Vec::new();
    let mut next_id: u32 = 1;

    for p in paths {
        let mut doc = Document::load(p).map_err(e)?;
        doc.renumber_objects_with(next_id);
        let page_ids: Vec<ObjectId> = doc.get_pages().values().copied().collect();
        for (id, obj) in doc.objects.into_iter() {
            if id.0 >= next_id {
                next_id = id.0 + 1;
            }
            // 关键：手动 insert 不更新 max_id，必须同步，否则后续 new_object_id
            // 生成的 Pages/Catalog id 会与内容对象撞车 → 覆盖 → 空白
            if id.0 > merged.max_id {
                merged.max_id = id.0;
            }
            merged.objects.insert(id, obj);
        }
        all_pages.extend(page_ids);
    }

    let pages_id = merged.new_object_id();
    let kids: Vec<Object> = all_pages.iter().map(|id| Object::Reference(*id)).collect();
    let count = all_pages.len() as i64;

    for pid in &all_pages {
        if let Ok(d) = merged.get_dictionary_mut(*pid) {
            d.set("Parent", Object::Reference(pages_id));
        }
    }

    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set("Kids", Object::Array(kids));
    pages_dict.set("Count", Object::Integer(count));
    merged
        .objects
        .insert(pages_id, Object::Dictionary(pages_dict));

    let catalog_id = merged.new_object_id();
    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    merged
        .objects
        .insert(catalog_id, Object::Dictionary(catalog));
    merged.trailer.set("Root", Object::Reference(catalog_id));

    // 不调 compress()：源流多已 FlateDecode 压缩，重压缩会损坏内容流/图片 → 空白页
    merged.save(out).map_err(e)?;
    Ok(())
}

/// 逐页拆分：每个源 PDF 的每页存为单独文件到 out_dir，返回生成的路径
pub fn split(path: &Path, out_dir: &Path) -> Result<Vec<String>, GlyphError> {
    let src = Document::load(path).map_err(e)?;
    let total = src.get_pages().len() as u32;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("split");
    let mut outs = Vec::new();
    for i in 1..=total {
        let mut doc = Document::load(path).map_err(e)?;
        let del: Vec<u32> = (1..=total).filter(|n| *n != i).collect();
        doc.delete_pages(&del);
        doc.prune_objects();
        doc.delete_zero_length_streams();
        doc.renumber_objects();
        let out = out_dir.join(format!("{stem}-p{i}.pdf"));
        doc.save(&out).map_err(e)?;
        outs.push(out.to_string_lossy().to_string());
    }
    Ok(outs)
}

/// 旋转指定页（pages_csv 空 = 全部；angle 任意，规整到 0/90/180/270）
pub fn rotate(path: &Path, pages_csv: &str, angle: i32, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    let page_map = doc.get_pages();
    let wanted = parse_pages(pages_csv);
    let ids: Vec<ObjectId> = if wanted.is_empty() {
        page_map.values().copied().collect()
    } else {
        wanted
            .iter()
            .filter_map(|n| page_map.get(n).copied())
            .collect()
    };
    let norm = angle.rem_euclid(360);
    for id in ids {
        if let Ok(d) = doc.get_dictionary_mut(id) {
            let cur = match d.get(b"Rotate") {
                Ok(Object::Integer(i)) => *i as i32,
                _ => 0,
            };
            d.set(
                "Rotate",
                Object::Integer((cur + norm).rem_euclid(360) as i64),
            );
        }
    }
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 删除指定页（pages_csv 逗号分隔，1-based）
pub fn delete(path: &Path, pages_csv: &str, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    let pages = parse_pages(pages_csv);
    if pages.is_empty() {
        return Err(GlyphError::Internal("没有要删除的页".into()));
    }
    doc.delete_pages(&pages);
    doc.prune_objects();
    doc.delete_zero_length_streams();
    doc.renumber_objects();
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 页数（前端展示用）
pub fn page_count(path: &Path) -> Result<u32, GlyphError> {
    let doc = Document::load(path).map_err(e)?;
    Ok(doc.get_pages().len() as u32)
}

/// 提取 PDF 纯文本（pdf-extract，纯 Rust）
pub fn extract_text(path: &Path) -> Result<String, GlyphError> {
    pdf_extract::extract_text(path)
        .map_err(|err| GlyphError::Internal(format!("提取文字失败: {err}")))
}

/// 解析 "1-3,5,8-10" → [[1,2,3],[5],[8,9,10]]，每个子数组为一组
fn parse_range_groups(s: &str) -> Vec<Vec<u32>> {
    s.split(',')
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .filter_map(|t| {
            if let Some((a, b)) = t.split_once('-') {
                let a = a.trim().parse::<u32>().ok()?;
                let b = b.trim().parse::<u32>().ok()?;
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                Some((lo..=hi).collect::<Vec<u32>>())
            } else {
                Some(vec![t.parse::<u32>().ok()?])
            }
        })
        .collect()
}

/// 提取指定页为新 PDF（pages_csv 逗号分隔，1-based；与 delete 互补）
pub fn extract(path: &Path, pages_csv: &str, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    let keep = parse_pages(pages_csv);
    if keep.is_empty() {
        return Err(GlyphError::Internal("没有要提取的页".into()));
    }
    let total = doc.get_pages().len() as u32;
    let del: Vec<u32> = (1..=total).filter(|n| !keep.contains(n)).collect();
    doc.delete_pages(&del);
    doc.prune_objects();
    doc.delete_zero_length_streams();
    doc.renumber_objects();
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 按范围拆分：spec 形如 "1-3,4-8"，每个范围输出一个文件；返回生成路径
pub fn split_ranges(path: &Path, spec: &str, out_dir: &Path) -> Result<Vec<String>, GlyphError> {
    let total = Document::load(path).map_err(e)?.get_pages().len() as u32;
    let groups: Vec<Vec<u32>> = parse_range_groups(spec)
        .into_iter()
        .map(|g| {
            g.into_iter()
                .filter(|n| *n >= 1 && *n <= total)
                .collect::<Vec<u32>>()
        })
        .filter(|g| !g.is_empty())
        .collect();
    if groups.is_empty() {
        return Err(GlyphError::Internal("没有有效的拆分范围".into()));
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("split");
    let mut outs = Vec::new();
    for group in &groups {
        let mut doc = Document::load(path).map_err(e)?;
        let del: Vec<u32> = (1..=total).filter(|n| !group.contains(n)).collect();
        doc.delete_pages(&del);
        doc.prune_objects();
        doc.delete_zero_length_streams();
        doc.renumber_objects();
        let name = if group.len() == 1 {
            format!("{stem}-p{}.pdf", group[0])
        } else {
            format!(
                "{stem}-p{}-{}.pdf",
                group.first().unwrap(),
                group.last().unwrap()
            )
        };
        let out = out_dir.join(name);
        doc.save(&out).map_err(e)?;
        outs.push(out.to_string_lossy().to_string());
    }
    Ok(outs)
}

/// 将多张图片合成为一个 PDF，每张图片一页并按 A4 等比缩放居中。
pub fn images_to_pdf(paths: &[&Path], out: &Path) -> Result<(), GlyphError> {
    if paths.is_empty() {
        return Err(GlyphError::Internal("没有要转换的图片".into()));
    }
    let mut doc = Document::with_version("1.5");
    let mut page_ids = Vec::new();
    for path in paths {
        let rgba = image::open(path)
            .map_err(|error| GlyphError::Internal(format!("decode: {error}")))?
            .to_rgba8();
        let (pixel_width, pixel_height) = rgba.dimensions();
        if pixel_width == 0 || pixel_height == 0 {
            return Err(GlyphError::Internal("图片尺寸无效".into()));
        }
        let mut rgb = image::RgbImage::new(pixel_width, pixel_height);
        for (source, target) in rgba.pixels().zip(rgb.pixels_mut()) {
            let alpha = u32::from(source[3]);
            for channel in 0..3 {
                target[channel] =
                    ((u32::from(source[channel]) * alpha + 255 * (255 - alpha)) / 255) as u8;
            }
        }
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
            .encode(
                &rgb,
                pixel_width,
                pixel_height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| GlyphError::Internal(format!("JPEG encode: {error}")))?;
        let image_id = doc.new_object_id();
        let mut image_dict = Dictionary::new();
        image_dict.set("Type", Object::Name(b"XObject".to_vec()));
        image_dict.set("Subtype", Object::Name(b"Image".to_vec()));
        image_dict.set("Width", Object::Integer(pixel_width as i64));
        image_dict.set("Height", Object::Integer(pixel_height as i64));
        image_dict.set("ColorSpace", Object::Name(b"DeviceRGB".to_vec()));
        image_dict.set("BitsPerComponent", Object::Integer(8));
        image_dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        doc.objects.insert(
            image_id,
            Object::Stream(lopdf::Stream::new(image_dict, jpeg)),
        );

        // 原版 jsPDF `format: [w, h]`、`unit: 'pt'`：页面尺寸等于图片像素数（1px = 1pt），铺满整页
        let page_width = pixel_width as f32;
        let page_height = pixel_height as f32;
        let content =
            format!("q {page_width:.3} 0 0 {page_height:.3} 0 0 cm /Im0 Do Q\n").into_bytes();
        let content_id = doc.new_object_id();
        doc.objects.insert(
            content_id,
            Object::Stream(lopdf::Stream::new(Dictionary::new(), content)),
        );

        let page_id = doc.new_object_id();
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Real(page_width),
                Object::Real(page_height),
            ]),
        );
        page.set(
            "Resources",
            Object::Dictionary({
                let mut resources = Dictionary::new();
                resources.set(
                    "XObject",
                    Object::Dictionary({
                        let mut xobjects = Dictionary::new();
                        xobjects.set("Im0", Object::Reference(image_id));
                        xobjects
                    }),
                );
                resources
            }),
        );
        page.set("Contents", Object::Reference(content_id));
        doc.objects.insert(page_id, Object::Dictionary(page));
        page_ids.push(page_id);
    }

    let pages_id = doc.new_object_id();
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set(
        "Kids",
        Object::Array(page_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    pages.set("Count", Object::Integer(page_ids.len() as i64));
    doc.objects.insert(pages_id, Object::Dictionary(pages));
    for page_id in &page_ids {
        if let Ok(page) = doc.get_dictionary_mut(*page_id) {
            page.set("Parent", Object::Reference(pages_id));
        }
    }
    let catalog_id = doc.new_object_id();
    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    doc.objects.insert(catalog_id, Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.save(out).map(|_| ()).map_err(e)
}

/// 将 PDF 页面渲染为图片（纯 Rust，pdf_oxide + tiny-skia，无需 pdfium.dll）
///
/// - `pages_csv`：逗号分隔的 1-based 页码，空 = 全部
/// - `dpi`：渲染分辨率（建议 96~300）
/// - `format`："png" | "jpg"/"jpeg"
/// - 返回生成的图片路径列表
pub fn to_images(
    path: &Path,
    pages_csv: &str,
    dpi: u32,
    format: &str,
    out_dir: &Path,
) -> Result<Vec<String>, GlyphError> {
    use pdf_oxide::api::Pdf;
    use pdf_oxide::rendering::RenderOptions;

    let mut pdf = Pdf::open(path).map_err(e)?;
    let total = pdf.page_count().map_err(e)?;
    let wanted = parse_pages(pages_csv);
    let targets: Vec<usize> = if wanted.is_empty() {
        (1..=total).collect()
    } else {
        wanted
            .iter()
            .map(|n| *n as usize)
            .filter(|n| *n >= 1 && *n <= total)
            .collect()
    };
    if targets.is_empty() {
        return Err(GlyphError::Internal("没有要导出的页".into()));
    }
    let is_jpg = format.eq_ignore_ascii_case("jpg") || format.eq_ignore_ascii_case("jpeg");
    let ext = if is_jpg { "jpg" } else { "png" };
    let opts = if is_jpg {
        RenderOptions::with_dpi(dpi.max(1)).as_jpeg(90)
    } else {
        RenderOptions::with_dpi(dpi.max(1))
    };
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("page");
    let mut outs = Vec::new();
    for p in targets {
        let img = pdf.render_page_with_options(p - 1, &opts).map_err(e)?;
        let out = out_dir.join(format!("{stem}-p{p}.{ext}"));
        img.save(&out).map_err(e)?;
        // pdf_oxide/image 保存时不写密度元数据（PNG 无 pHYs / JPEG 无 JFIF 密度），
        // 导致像素虽是 dpi 对应尺寸但资源管理器仍按 96dpi 显示。这里回写真实 DPI。
        if is_jpg {
            let _ = embed_jpeg_dpi(&out, dpi);
        } else {
            let _ = embed_png_dpi(&out, dpi);
        }
        outs.push(out.to_string_lossy().to_string());
    }
    Ok(outs)
}

/// 标准 CRC32（zlib/PNG 多项式 0xEDB88320）
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 在 PNG 中写入/替换 pHYs 块（物理像素密度，单位=米），紧跟 IHDR。
/// 非预期结构则静默跳过，不阻断导出。
fn embed_png_dpi(path: &Path, dpi: u32) -> Result<(), GlyphError> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let bytes = std::fs::read(path).map_err(e)?;
    // 签名(8) + IHDR 块固定 25 字节（4 长度 + 4 类型 + 13 数据 + 4 CRC）
    if bytes.len() < 33 || &bytes[0..8] != SIG {
        return Ok(());
    }
    let ppm = (dpi.max(1) as f64 * 39.3701).round().max(1.0) as u32; // 像素/米
    let mut data = Vec::with_capacity(9);
    data.extend_from_slice(&ppm.to_be_bytes());
    data.extend_from_slice(&ppm.to_be_bytes());
    data.push(1); // 1 = 以米为单位
    let mut phys: Vec<u8> = Vec::with_capacity(21);
    phys.extend_from_slice(&(data.len() as u32).to_be_bytes());
    phys.extend_from_slice(b"pHYs");
    phys.extend_from_slice(&data);
    let mut crc_input = Vec::with_capacity(13);
    crc_input.extend_from_slice(b"pHYs");
    crc_input.extend_from_slice(&data);
    phys.extend_from_slice(&crc32(&crc_input).to_be_bytes());

    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + phys.len());
    out.extend_from_slice(&bytes[0..33]); // 签名 + IHDR
    out.extend_from_slice(&phys);
    // 其余块，跳过已存在的 pHYs（避免重复）
    let mut pos = 33;
    while pos + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let end = pos + 8 + len + 4;
        if end > bytes.len() {
            break;
        }
        if ctype != b"pHYs" {
            out.extend_from_slice(&bytes[pos..end]);
        }
        pos = end;
    }
    std::fs::write(path, out).map_err(e)
}

/// 在 JPEG 中写入/替换 JFIF APP0 密度（units=1=dpi）。找不到 JFIF 则插入一个。
fn embed_jpeg_dpi(path: &Path, dpi: u32) -> Result<(), GlyphError> {
    let bytes = std::fs::read(path).map_err(e)?;
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Ok(());
    }
    let d = (dpi.clamp(1, 65535)) as u16;
    let mut pos = 2;
    while pos + 4 <= bytes.len() {
        if bytes[pos] != 0xFF {
            break;
        }
        let marker = bytes[pos + 1];
        if marker == 0xDA {
            break; // SOS，之后为压缩数据
        }
        let seglen = u16::from_be_bytes(bytes[pos + 2..pos + 4].try_into().unwrap()) as usize;
        // APP0 + "JFIF\0"：标识(5) 后跟 版本(2) 单位(1) Xdensity(2) Ydensity(2)
        if marker == 0xE0 && pos + 9 <= bytes.len() && &bytes[pos + 4..pos + 9] == b"JFIF\0" {
            let base = pos + 4 + 5 + 2; // 跳过 "JFIF\0" + 版本 2 字节 → 单位字节
            if base + 5 <= bytes.len() {
                let mut out = bytes.clone();
                out[base] = 1; // units = dpi
                out[base + 1..base + 3].copy_from_slice(&d.to_be_bytes());
                out[base + 3..base + 5].copy_from_slice(&d.to_be_bytes());
                return std::fs::write(path, out).map_err(e);
            }
            return Ok(());
        }
        if seglen < 2 {
            break;
        }
        pos += 2 + seglen;
    }
    // 未找到 JFIF APP0 → 在 SOI 后插入一个最小 JFIF
    let mut app0: Vec<u8> = Vec::with_capacity(20);
    app0.extend_from_slice(&[0xFF, 0xE0]);
    app0.extend_from_slice(&16u16.to_be_bytes()); // 段长度
    app0.extend_from_slice(b"JFIF\0");
    app0.extend_from_slice(&[1, 1]); // version 1.1
    app0.push(1); // units = dpi
    app0.extend_from_slice(&d.to_be_bytes());
    app0.extend_from_slice(&d.to_be_bytes());
    app0.extend_from_slice(&[0, 0]); // 无缩略图
    let mut out = Vec::with_capacity(bytes.len() + app0.len());
    out.extend_from_slice(&bytes[0..2]); // SOI
    out.extend_from_slice(&app0);
    out.extend_from_slice(&bytes[2..]);
    std::fs::write(path, out).map_err(e)
}

/// 整理页面：按 `order_csv`（1-based，逗号分隔，可重复）重排/复制页面。
pub fn organize(path: &Path, order_csv: &str, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    let order = parse_pages(order_csv);
    if order.is_empty() {
        return Err(GlyphError::Internal("缺少页面顺序".into()));
    }
    if let Some(bad) = order.iter().find(|n| **n < 1 || **n > total) {
        return Err(GlyphError::Internal(format!("页码超出范围：{bad}")));
    }
    let pages_id = doc.new_object_id();
    let old_ids: Vec<ObjectId> = order
        .iter()
        .filter_map(|n| page_map.get(n).copied())
        .collect();
    let mut new_ids = Vec::with_capacity(old_ids.len());
    for old_id in old_ids {
        let mut page = doc.get_dictionary(old_id).map_err(e)?.clone();
        page.set("Parent", Object::Reference(pages_id));
        let new_id = doc.add_object(Object::Dictionary(page));
        new_ids.push(new_id);
    }
    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set(
        "Kids",
        Object::Array(new_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    pages_dict.set("Count", Object::Integer(new_ids.len() as i64));
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
    let catalog = doc.catalog_mut().map_err(e)?;
    catalog.set("Pages", Object::Reference(pages_id));
    // 旧页树节点（以及只被旧页引用的内容）已无引用；保留被书签等引用的对象
    doc.prune_objects();
    doc.delete_zero_length_streams();
    doc.renumber_objects();
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 读取页面可视化区域（CropBox 优先，否则 MediaBox），返回规范化后的 (x0, y0, x1, y1)
fn page_box(doc: &Document, page_id: ObjectId) -> (f32, f32, f32, f32) {
    let read = |key: &[u8]| -> Option<(f32, f32, f32, f32)> {
        let page = doc.get_dictionary(page_id).ok()?;
        let (_, obj) = doc.dereference(page.get(key).ok()?).ok()?;
        let arr = obj.as_array().ok()?;
        if arr.len() < 4 {
            return None;
        }
        let mut vals = [0f32; 4];
        for (i, slot) in vals.iter_mut().enumerate() {
            let (_, item) = doc.dereference(arr.get(i)?).ok()?;
            *slot = item.as_float().ok()?;
        }
        Some((vals[0], vals[1], vals[2], vals[3]))
    };
    let (a, b, c, d) = read(b"CropBox")
        .or_else(|| read(b"MediaBox"))
        .unwrap_or((0.0, 0.0, 595.0, 842.0));
    (a.min(c), b.min(d), a.max(c), b.max(d))
}

/// 确保页面持有可修改的内联 Resources 字典：缺失时从父节点继承的字典复制一份。
fn ensure_page_resources(doc: &mut Document, page_id: ObjectId) -> Result<(), GlyphError> {
    let has_inline = doc
        .get_dictionary(page_id)
        .map_err(e)?
        .get(b"Resources")
        .map(|obj| matches!(obj, Object::Dictionary(_)))
        .unwrap_or(false);
    if has_inline {
        return Ok(());
    }
    fn resolve_resources(doc: &Document, node: &Dictionary) -> Option<Dictionary> {
        match node.get(b"Resources") {
            Ok(Object::Dictionary(dict)) => Some(dict.clone()),
            Ok(Object::Reference(id)) => doc.get_dictionary(*id).ok().cloned(),
            _ => {
                let parent = node.get(b"Parent").and_then(Object::as_reference).ok()?;
                let parent_dict = doc.get_dictionary(parent).ok()?;
                resolve_resources(doc, parent_dict)
            }
        }
    }
    let existing = {
        let page = doc.get_dictionary(page_id).map_err(e)?;
        resolve_resources(doc, page)
    };
    let page = doc.get_dictionary_mut(page_id).map_err(e)?;
    page.set(
        "Resources",
        Object::Dictionary(existing.unwrap_or_default()),
    );
    Ok(())
}

/// 向页面资源的某个分类字典（如 XObject / Font）写入一项；分类若是间接引用会解引用后内联。
fn add_resource_entry(
    doc: &mut Document,
    page_id: ObjectId,
    category: &[u8],
    name: &[u8],
    target: ObjectId,
) -> Result<(), GlyphError> {
    ensure_page_resources(doc, page_id)?;
    let existing = {
        let page = doc.get_dictionary(page_id).map_err(e)?;
        let resources = page.get(b"Resources").ok().and_then(|o| o.as_dict().ok());
        match resources.and_then(|r| r.get(category).ok()) {
            Some(Object::Dictionary(dict)) => Some(dict.clone()),
            Some(Object::Reference(id)) => doc.get_dictionary(*id).ok().cloned(),
            _ => None,
        }
    };
    let page = doc.get_dictionary_mut(page_id).map_err(e)?;
    let resources = page
        .get_mut(b"Resources")
        .map_err(e)?
        .as_dict_mut()
        .map_err(e)?;
    let mut dict = existing.unwrap_or_default();
    dict.set(name, Object::Reference(target));
    resources.set(category, Object::Dictionary(dict));
    Ok(())
}

/// 解析手动输入的边距（空 = 0）
fn parse_margin(s: &str) -> Result<f32, GlyphError> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(0.0);
    }
    let value = t
        .parse::<f32>()
        .map_err(|_| GlyphError::Internal(format!("无效边距：{t}")))?;
    if !value.is_finite() || value < 0.0 {
        return Err(GlyphError::Internal(format!("无效边距：{t}")));
    }
    Ok(value)
}

/// 裁剪指定页（margins = [上, 下, 左, 右]，单位 pt，写入 CropBox）
pub fn crop(path: &Path, pages_csv: &str, margins: [f32; 4], out: &Path) -> Result<(), GlyphError> {
    if margins.iter().all(|m| *m == 0.0) {
        return Err(GlyphError::Internal("裁剪边距全为 0".into()));
    }
    let mut doc = Document::load(path).map_err(e)?;
    let page_map = doc.get_pages();
    let wanted = parse_pages(pages_csv);
    let ids: Vec<ObjectId> = if wanted.is_empty() {
        page_map.values().copied().collect()
    } else {
        wanted
            .iter()
            .filter_map(|n| page_map.get(n).copied())
            .collect()
    };
    if ids.is_empty() {
        return Err(GlyphError::Internal("没有要裁剪的页".into()));
    }
    let [top, bottom, left, right] = margins;
    for id in ids {
        let (x0, y0, x1, y1) = page_box(&doc, id);
        let nx0 = x0 + left;
        let ny0 = y0 + bottom;
        let nx1 = x1 - right;
        let ny1 = y1 - top;
        if nx1 - nx0 < 1.0 || ny1 - ny0 < 1.0 {
            return Err(GlyphError::Internal("裁剪边距过大，页面无剩余区域".into()));
        }
        let page = doc.get_dictionary_mut(id).map_err(e)?;
        page.set(
            "CropBox",
            Object::Array(vec![
                Object::Real(nx0),
                Object::Real(ny0),
                Object::Real(nx1),
                Object::Real(ny1),
            ]),
        );
    }
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 页面整理用的解析入口，供 UI 侧做前置校验
pub fn validate_order(order_csv: &str) -> Result<(), GlyphError> {
    if parse_pages(order_csv).is_empty() {
        return Err(GlyphError::Internal("缺少页面顺序".into()));
    }
    Ok(())
}

/// 裁剪边距解析，供 UI 侧复用同一套校验（空 = 0，负数/非数字报错）
pub fn parse_crop_margin(text: &str) -> Result<f32, GlyphError> {
    parse_margin(text)
}

/// 压缩 PDF：`level` 为 "lossless"（仅清理+Flate 压缩流）/ "balanced"（重渲染 JPEG）/
/// "extreme"（更低 DPI 与质量）。返回 (压缩前字节数, 压缩后字节数)。
pub fn compress(path: &Path, level: &str, out: &Path) -> Result<(u64, u64), GlyphError> {
    let before = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    match level {
        "balanced" | "extreme" => {
            use pdf_oxide::api::Pdf;
            use pdf_oxide::rendering::RenderOptions;
            let (dpi, quality) = if level == "balanced" {
                (110u32, 70u8)
            } else {
                (72u32, 45u8)
            };
            let src = Document::load(path).map_err(e)?;
            let sizes: Vec<(f32, f32)> = src
                .get_pages()
                .values()
                .map(|id| {
                    let (x0, y0, x1, y1) = page_box(&src, *id);
                    ((x1 - x0).max(1.0), (y1 - y0).max(1.0))
                })
                .collect();
            if sizes.is_empty() {
                return Err(GlyphError::Internal("PDF 没有页面".into()));
            }
            let mut pdf = Pdf::open(path).map_err(e)?;
            let opts = RenderOptions::with_dpi(dpi).as_jpeg(quality);
            let mut rendered = Vec::with_capacity(sizes.len());
            for index in 0..sizes.len() {
                let img = pdf.render_page_with_options(index, &opts).map_err(|err| {
                    GlyphError::Internal(format!("渲染第 {} 页失败: {err}", index + 1))
                })?;
                rendered.push((img.data, img.width, img.height));
            }
            jpeg_pages_to_pdf(&rendered, &sizes, out)?;
        }
        _ => {
            let mut doc = Document::load(path).map_err(e)?;
            doc.delete_zero_length_streams();
            doc.prune_objects();
            doc.renumber_objects();
            doc.compress();
            doc.save(out).map_err(e)?;
        }
    }
    let after = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    Ok((before, after))
}

/// 用现成 JPEG 字节按给定页面尺寸（pt）重建 PDF（压缩重渲染用）
fn jpeg_pages_to_pdf(
    pages: &[(Vec<u8>, u32, u32)],
    sizes: &[(f32, f32)],
    out: &Path,
) -> Result<(), GlyphError> {
    let mut doc = Document::with_version("1.5");
    let mut page_ids = Vec::new();
    for ((jpeg, width, height), (page_width, page_height)) in pages.iter().zip(sizes.iter()) {
        let image_id = doc.new_object_id();
        let mut image_dict = Dictionary::new();
        image_dict.set("Type", Object::Name(b"XObject".to_vec()));
        image_dict.set("Subtype", Object::Name(b"Image".to_vec()));
        image_dict.set("Width", Object::Integer(*width as i64));
        image_dict.set("Height", Object::Integer(*height as i64));
        image_dict.set("ColorSpace", Object::Name(b"DeviceRGB".to_vec()));
        image_dict.set("BitsPerComponent", Object::Integer(8));
        image_dict.set("Filter", Object::Name(b"DCTDecode".to_vec()));
        doc.objects.insert(
            image_id,
            Object::Stream(lopdf::Stream::new(image_dict, jpeg.clone())),
        );
        let content =
            format!("q {page_width:.3} 0 0 {page_height:.3} 0 0 cm /Im0 Do Q\n").into_bytes();
        let content_id = doc.new_object_id();
        doc.objects.insert(
            content_id,
            Object::Stream(lopdf::Stream::new(Dictionary::new(), content)),
        );
        let page_id = doc.new_object_id();
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Real(*page_width),
                Object::Real(*page_height),
            ]),
        );
        let mut xobjects = Dictionary::new();
        xobjects.set("Im0", Object::Reference(image_id));
        let mut resources = Dictionary::new();
        resources.set("XObject", Object::Dictionary(xobjects));
        page.set("Resources", Object::Dictionary(resources));
        page.set("Contents", Object::Reference(content_id));
        doc.objects.insert(page_id, Object::Dictionary(page));
        page_ids.push(page_id);
    }
    let pages_id = doc.new_object_id();
    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set(
        "Kids",
        Object::Array(page_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    pages_dict.set("Count", Object::Integer(page_ids.len() as i64));
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
    for page_id in &page_ids {
        if let Ok(page) = doc.get_dictionary_mut(*page_id) {
            page.set("Parent", Object::Reference(pages_id));
        }
    }
    let catalog_id = doc.new_object_id();
    let mut catalog = Dictionary::new();
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    doc.objects.insert(catalog_id, Object::Dictionary(catalog));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.save(out).map(|_| ()).map_err(e)
}

/// 在每页叠加文字水印（渲染为带 SMask 的图片 XObject）
/// - `pos`：0 居中 / 1 左上 / 2 右上 / 3 左下 / 4 右下
/// - `opacity_pct`：5..=100
/// - `color`：RGB
/// - `rotate_deg`：旋转角度（0 或 45）
pub fn watermark(
    path: &Path,
    text: &str,
    pos: usize,
    opacity_pct: u8,
    color: [u8; 3],
    rotate_deg: f32,
    out: &Path,
) -> Result<(), GlyphError> {
    use ab_glyph::PxScale;
    use image::{Rgba, RgbaImage};
    use imageproc::drawing::{draw_text_mut, text_size};
    use imageproc::geometric_transformations::{Border, Interpolation, rotate_about_center};

    if text.trim().is_empty() {
        return Err(GlyphError::Internal("水印文字为空".into()));
    }
    let font = crate::watermark::system_font()
        .ok_or_else(|| GlyphError::NotFound("system font".to_string()))?;
    let scale = PxScale::from(64.0f32);
    let (tw, th) = text_size(scale, font, text);
    let pad = 16u32;
    let (w, h) = (tw + pad * 2, th + pad * 2);
    let mut mask = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 0]));
    draw_text_mut(
        &mut mask,
        Rgba([255, 255, 255, 255]),
        pad as i32,
        pad as i32,
        scale,
        font,
        text,
    );
    if rotate_deg.abs() > 0.01 {
        let theta = rotate_deg.to_radians();
        let (c, s) = (theta.cos().abs(), theta.sin().abs());
        let rw = (w as f32 * c + h as f32 * s).ceil() as u32 + 2;
        let rh = (w as f32 * s + h as f32 * c).ceil() as u32 + 2;
        let mut canvas = RgbaImage::from_pixel(rw, rh, Rgba([255, 255, 255, 0]));
        image::imageops::overlay(
            &mut canvas,
            &mask,
            ((rw.saturating_sub(w)) / 2) as i64,
            ((rh.saturating_sub(h)) / 2) as i64,
        );
        mask = rotate_about_center(
            &canvas,
            theta,
            Interpolation::Bilinear,
            Border::Constant(Rgba([255, 255, 255, 0])),
        );
    }
    let (iw, ih) = mask.dimensions();
    if iw == 0 || ih == 0 {
        return Err(GlyphError::Internal("水印渲染尺寸无效".into()));
    }
    let opacity = opacity_pct.clamp(5, 100) as u32;
    let mask_bytes: Vec<u8> = mask
        .pixels()
        .map(|p| (u32::from(p.0[3]) * opacity / 100) as u8)
        .collect();
    let rgb_bytes: Vec<u8> = color
        .iter()
        .copied()
        .cycle()
        .take((iw as usize) * (ih as usize) * 3)
        .collect();

    let mut doc = Document::load(path).map_err(e)?;
    let page_ids: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    if page_ids.is_empty() {
        return Err(GlyphError::Internal("PDF 没有页面".into()));
    }
    let mask_id = doc.new_object_id();
    let mut mask_dict = Dictionary::new();
    mask_dict.set("Type", Object::Name(b"XObject".to_vec()));
    mask_dict.set("Subtype", Object::Name(b"Image".to_vec()));
    mask_dict.set("Width", Object::Integer(iw as i64));
    mask_dict.set("Height", Object::Integer(ih as i64));
    mask_dict.set("ColorSpace", Object::Name(b"DeviceGray".to_vec()));
    mask_dict.set("BitsPerComponent", Object::Integer(8));
    let mut mask_stream = lopdf::Stream::new(mask_dict, mask_bytes);
    let _ = mask_stream.compress();
    doc.objects.insert(mask_id, Object::Stream(mask_stream));

    let image_id = doc.new_object_id();
    let mut image_dict = Dictionary::new();
    image_dict.set("Type", Object::Name(b"XObject".to_vec()));
    image_dict.set("Subtype", Object::Name(b"Image".to_vec()));
    image_dict.set("Width", Object::Integer(iw as i64));
    image_dict.set("Height", Object::Integer(ih as i64));
    image_dict.set("ColorSpace", Object::Name(b"DeviceRGB".to_vec()));
    image_dict.set("BitsPerComponent", Object::Integer(8));
    image_dict.set("SMask", Object::Reference(mask_id));
    let mut image_stream = lopdf::Stream::new(image_dict, rgb_bytes);
    let _ = image_stream.compress();
    doc.objects.insert(image_id, Object::Stream(image_stream));

    for page_id in page_ids {
        let (x0, y0, x1, y1) = page_box(&doc, page_id);
        let (bw, bh) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
        let margin = 24.0f32;
        let avail_w = (bw - 2.0 * margin).max(1.0);
        let avail_h = (bh - 2.0 * margin).max(1.0);
        let k = (bw * 0.6 / iw as f32)
            .min(bh * 0.4 / ih as f32)
            .min(avail_w / iw as f32)
            .min(avail_h / ih as f32)
            .min(1.0);
        let dw = iw as f32 * k;
        let dh = ih as f32 * k;
        let (px, py) = match pos {
            1 => (x0 + margin, y1 - margin - dh),
            2 => (x1 - margin - dw, y1 - margin - dh),
            3 => (x0 + margin, y0 + margin),
            4 => (x1 - margin - dw, y0 + margin),
            _ => (x0 + (bw - dw) / 2.0, y0 + (bh - dh) / 2.0),
        };
        let content = format!("q {dw:.3} 0 0 {dh:.3} {px:.3} {py:.3} cm /GlyphWm Do Q\n");
        add_resource_entry(&mut doc, page_id, b"XObject", b"GlyphWm", image_id)?;
        doc.add_page_contents(page_id, content.into_bytes())
            .map_err(e)?;
    }
    doc.save(out).map_err(e)?;
    Ok(())
}

/// Helvetica 估算字宽（用于页码文本定位），单位 em
fn helv_width(text: &str, size: f32) -> f32 {
    let units: f32 = text
        .chars()
        .map(|c| match c {
            ' ' | '/' => 0.278,
            '-' => 0.333,
            'P' => 0.667,
            'N' => 0.722,
            '0'..='9' => 0.556,
            _ => 0.556,
        })
        .sum();
    units * size
}

fn pn_label(format: usize, n: u32, total: u32) -> String {
    match format {
        1 => format!("{n} / {total}"),
        2 => format!("Page {n} of {total}"),
        3 => format!("- {n} -"),
        _ => n.to_string(),
    }
}

fn escape_pdf_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' | '(' | ')' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// 添加页码（内置 Helvetica 字体，文本为 ASCII）
/// - `format`：0 "1" / 1 "1 / N" / 2 "Page 1 of N" / 3 "- 1 -"
/// - `pos`：0 底部居中 / 1 右下 / 2 左下 / 3 顶部居中 / 4 右上 / 5 左上
pub fn add_page_numbers(
    path: &Path,
    pages_csv: &str,
    format: usize,
    pos: usize,
    start: u32,
    out: &Path,
) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    let page_map = doc.get_pages();
    let total = page_map.len() as u32;
    if total == 0 {
        return Err(GlyphError::Internal("PDF 没有页面".into()));
    }
    let wanted = parse_pages(pages_csv);
    let targets: Vec<(u32, ObjectId)> = if wanted.is_empty() {
        page_map.iter().map(|(n, id)| (*n, *id)).collect()
    } else {
        let mut list: Vec<(u32, ObjectId)> = wanted
            .iter()
            .filter_map(|n| page_map.get(n).map(|id| (*n, *id)))
            .collect();
        list.sort_by_key(|(n, _)| *n);
        list
    };
    if targets.is_empty() {
        return Err(GlyphError::Internal("没有要添加页码的页".into()));
    }
    let mut font_dict = Dictionary::new();
    font_dict.set("Type", Object::Name(b"Font".to_vec()));
    font_dict.set("Subtype", Object::Name(b"Type1".to_vec()));
    font_dict.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
    let font_id = doc.add_object(Object::Dictionary(font_dict));
    let size = 10.5f32;
    for (seq, (_, page_id)) in targets.iter().enumerate() {
        let label = pn_label(format, start + seq as u32, total);
        let escaped = escape_pdf_text(&label);
        let (x0, y0, x1, y1) = page_box(&doc, *page_id);
        let (bw, _) = ((x1 - x0).max(1.0), (y1 - y0).max(1.0));
        let margin_x = 32.0f32;
        let margin_y = 24.0f32;
        let width = helv_width(&label, size);
        let (x, y) = match pos {
            1 => (x1 - margin_x - width, y0 + margin_y),
            2 => (x0 + margin_x, y0 + margin_y),
            3 => (x0 + (bw - width) / 2.0, y1 - margin_y - size),
            4 => (x1 - margin_x - width, y1 - margin_y - size),
            5 => (x0 + margin_x, y1 - margin_y - size),
            _ => (x0 + (bw - width) / 2.0, y0 + margin_y),
        };
        let content =
            format!("q BT /GlyphPageNum {size} Tf 1 0 0 1 {x:.2} {y:.2} Tm ({escaped}) Tj ET Q\n");
        add_resource_entry(&mut doc, *page_id, b"Font", b"GlyphPageNum", font_id)?;
        doc.add_page_contents(*page_id, content.into_bytes())
            .map_err(e)?;
    }
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 生成 /ID 数组用的伪随机 16 字节
fn random_file_id() -> Vec<u8> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let mut x = nanos ^ ((std::process::id() as u64) << 32) ^ 0x2545_f491_4f6c_dd1d;
    (0..16)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x & 0xff) as u8
        })
        .collect()
}

/// 加密 PDF（AES-128，V4/R4），打开时需要输入 `password`
pub fn protect(path: &Path, password: &str, out: &Path) -> Result<(), GlyphError> {
    use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
    use lopdf::{EncryptionState, EncryptionVersion, Permissions};

    if password.is_empty() {
        return Err(GlyphError::Internal("密码不能为空".into()));
    }
    let mut doc = Document::load(path).map_err(e)?;
    if doc.is_encrypted() {
        return Err(GlyphError::Internal("PDF 已加密".into()));
    }
    let has_id = doc
        .trailer
        .get(b"ID")
        .ok()
        .and_then(|obj| obj.as_array().ok())
        .map(|arr| !arr.is_empty())
        .unwrap_or(false);
    if !has_id {
        let id = Object::string_literal(random_file_id());
        doc.trailer.set("ID", Object::Array(vec![id.clone(), id]));
    }
    let crypt_filter: std::sync::Arc<dyn CryptFilter> = std::sync::Arc::new(Aes128CryptFilter);
    let state = EncryptionState::try_from(EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: std::collections::BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: password,
        user_password: password,
        permissions: Permissions::default(),
    })
    .map_err(|err| GlyphError::Internal(format!("加密失败: {err}")))?;
    doc.encrypt(&state)
        .map_err(|err| GlyphError::Internal(format!("加密失败: {err}")))?;
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 解密 PDF（提供密码，输出无加密副本）
pub fn unlock(path: &Path, password: &str, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    if !doc.is_encrypted() {
        return Err(GlyphError::Internal("PDF 未加密".into()));
    }
    doc.decrypt(password)
        .map_err(|err| GlyphError::Internal(format!("解密失败（密码错误？）: {err}")))?;
    doc.encryption_state = None;
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 按页提取文本（pdf-extract），供 Markdown 转换 / 对比使用
pub fn extract_pages_text(path: &Path) -> Result<Vec<String>, GlyphError> {
    pdf_extract::extract_text_by_pages(path)
        .map_err(|err| GlyphError::Internal(format!("提取文字失败: {err}")))
}

/// PDF → Markdown：按文本行做轻量启发式（标题 / 列表 / 段落，页间用分隔线）
pub fn to_markdown(path: &Path) -> Result<String, GlyphError> {
    let pages = extract_pages_text(path)?;
    let mut sections = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let section = page_markdown(page, index == 0);
        if !section.is_empty() {
            sections.push(section);
        }
    }
    if sections.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("{}\n", sections.join("\n\n---\n\n")))
}

fn page_markdown(text: &str, title_page: bool) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut paragraph = String::new();
    let flush = |paragraph: &mut String, blocks: &mut Vec<String>| {
        let trimmed = paragraph.trim();
        if !trimmed.is_empty() {
            blocks.push(trimmed.to_string());
        }
        paragraph.clear();
    };
    for raw in text.lines() {
        let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = line.trim();
        if line.is_empty() {
            // pdf-extract 常在每行之间插空行，段落边界交给标题/列表/分页决定
            continue;
        }
        if let Some(item) = bullet_item(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(format!("- {item}"));
            continue;
        }
        if title_page && blocks.is_empty() && paragraph.is_empty() {
            blocks.push(format!("# {line}"));
            continue;
        }
        if is_markdown_heading(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(format!("## {line}"));
            continue;
        }
        append_wrapped(&mut paragraph, line);
    }
    flush(&mut paragraph, &mut blocks);
    blocks.join("\n\n")
}

fn bullet_item(line: &str) -> Option<&str> {
    let mut chars = line.chars();
    let first = chars.next()?;
    if !matches!(first, '•' | '·' | '●' | '○' | '▪' | '-' | '*') {
        return None;
    }
    let rest = chars.as_str();
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let item = rest.trim();
    (!item.is_empty()).then_some(item)
}

fn is_markdown_heading(line: &str) -> bool {
    let count = line.chars().count();
    if count == 0 || count > 48 {
        return false;
    }
    if line.ends_with(['.', ',', ';', ':', '。', '，', '；', '：', '、']) {
        return false;
    }
    let numbered = line.split_whitespace().next().is_some_and(|token| {
        let core = token.trim_end_matches('.');
        !core.is_empty()
            && core.chars().next().is_some_and(|c| c.is_ascii_digit())
            && core.chars().all(|c| c.is_ascii_digit() || c == '.')
    });
    if numbered {
        return true;
    }
    if line.chars().any(|c| c.is_ascii_alphabetic()) {
        return line
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(|c| !c.is_lowercase());
    }
    line.starts_with('第')
        && (line.chars().any(|c| matches!(c, '章' | '节')) || line.contains("部分"))
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{3000}'..='\u{303f}'
            | '\u{ff00}'..='\u{ffef}'
    )
}

fn append_wrapped(paragraph: &mut String, line: &str) {
    if paragraph.is_empty() {
        paragraph.push_str(line);
        return;
    }
    if paragraph.ends_with('-')
        && paragraph.len() > 1
        && line.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
    {
        paragraph.pop();
        paragraph.push_str(line);
        return;
    }
    let boundary_cjk = paragraph.chars().next_back().is_some_and(is_cjk)
        || line.chars().next().is_some_and(is_cjk);
    if !boundary_cjk {
        paragraph.push(' ');
    }
    paragraph.push_str(line);
}

/// 修复 PDF：容错加载（空密码加密文件先解密）、重建页树、清理孤立对象并重压缩保存
pub fn repair(path: &Path, out: &Path) -> Result<(), GlyphError> {
    let mut doc = Document::load(path).map_err(e)?;
    if doc.is_encrypted() {
        doc.decrypt("")
            .map_err(|err| GlyphError::Internal(format!("PDF 已加密，无法修复: {err}")))?;
        doc.encryption_state = None;
    }
    let page_ids: Vec<ObjectId> = doc
        .page_iter()
        .filter(|id| doc.get_dictionary(*id).is_ok())
        .collect();
    if page_ids.is_empty() {
        return Err(GlyphError::Internal("PDF 没有可修复的页面".into()));
    }
    let pages_id = doc.new_object_id();
    let kids = page_ids.iter().map(|id| Object::Reference(*id)).collect();
    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set("Kids", Object::Array(kids));
    pages_dict.set("Count", Object::Integer(page_ids.len() as i64));
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
    for id in &page_ids {
        if let Ok(page) = doc.get_dictionary_mut(*id) {
            page.set("Parent", Object::Reference(pages_id));
            if page.get(b"Type").ok().and_then(|t| t.as_name().ok()) != Some(b"Page") {
                page.set("Type", Object::Name(b"Page".to_vec()));
            }
        }
    }
    let catalog_id = match doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|object| object.as_reference().ok())
    {
        Some(id) if doc.get_dictionary(id).is_ok() => id,
        _ => doc.new_object_id(),
    };
    let catalog = doc.get_dictionary_mut(catalog_id).map_err(e)?;
    catalog.set("Type", Object::Name(b"Catalog".to_vec()));
    catalog.set("Pages", Object::Reference(pages_id));
    doc.trailer.set("Root", Object::Reference(catalog_id));
    doc.prune_objects();
    doc.delete_zero_length_streams();
    doc.renumber_objects();
    doc.compress();
    doc.save(out).map_err(e)?;
    Ok(())
}

/// 对比两个 PDF：分别按页提取文本，返回 (A 各页文本, B 各页文本)
pub fn compare_pages(a: &Path, b: &Path) -> Result<(Vec<String>, Vec<String>), GlyphError> {
    let left = extract_pages_text(a)?;
    let right = extract_pages_text(b)?;
    Ok((left, right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    #[test]
    fn images_to_pdf_creates_renderable_pages() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("glyph-pdf-test-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = {
            let mut sources = Vec::new();
            for (name, width, height) in [("portrait.png", 20, 40), ("landscape.png", 40, 20)] {
                let path = dir.join(name);
                let mut pixels = Vec::new();
                for index in 0..width * height {
                    pixels.extend_from_slice(&[(index % 256) as u8, 80, 160]);
                }
                image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap())
                    .write_image(&pixels, width, height, image::ExtendedColorType::Rgb8)
                    .unwrap();
                sources.push(path);
            }
            let transparent = dir.join("transparent.png");
            image::codecs::png::PngEncoder::new(std::fs::File::create(&transparent).unwrap())
                .write_image(&[220, 20, 20, 0], 1, 1, image::ExtendedColorType::Rgba8)
                .unwrap();
            sources.push(transparent);
            let output = dir.join("images.pdf");
            let sources = sources
                .iter()
                .map(|path| path.as_path())
                .collect::<Vec<_>>();
            images_to_pdf(&sources, &output).unwrap();
            assert_eq!(Document::load(&output).unwrap().get_pages().len(), 3);
            let mut renderer = pdf_oxide::api::Pdf::open(&output).unwrap();
            let options = pdf_oxide::rendering::RenderOptions::with_dpi(72);
            for page in 0..3 {
                let rendered = renderer.render_page_with_options(page, &options).unwrap();
                assert!(rendered.width > 0);
                assert!(rendered.height > 0);
                let raster = image::load_from_memory(rendered.as_bytes())
                    .unwrap()
                    .to_rgb8();
                if page < 2 {
                    assert!(raster.pixels().any(|pixel| pixel.0 != [255, 255, 255]));
                } else {
                    assert!(raster.pixels().all(|pixel| pixel.0 == [255, 255, 255]));
                }
            }
            Ok::<(), GlyphError>(())
        };
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn images_to_pdf_pages_match_pixel_size_in_points() {
        // 原版 jsPDF `format: [w, h]` + `unit: 'pt'`：每页 MediaBox 等于对应图片像素尺寸
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("glyph-pdf-geo-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = (|| -> Result<(), GlyphError> {
            let mut sources = Vec::new();
            for (name, width, height) in [("a.png", 10, 20), ("b.png", 30, 12)] {
                let path = dir.join(name);
                let pixels = vec![128u8; (width * height * 3) as usize];
                image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap())
                    .write_image(&pixels, width, height, image::ExtendedColorType::Rgb8)
                    .unwrap();
                sources.push(path);
            }
            let output = dir.join("images.pdf");
            let refs = sources
                .iter()
                .map(|path| path.as_path())
                .collect::<Vec<_>>();
            images_to_pdf(&refs, &output)?;
            let doc = Document::load(&output).unwrap();
            let sizes: Vec<(f32, f32)> = doc
                .get_pages()
                .values()
                .map(|id| {
                    let page = doc.get_dictionary(*id).unwrap();
                    let media = page.get(b"MediaBox").unwrap().as_array().unwrap();
                    (media[2].as_float().unwrap(), media[3].as_float().unwrap())
                })
                .collect();
            assert_eq!(sizes, [(10.0, 20.0), (30.0, 12.0)]);
            Ok::<(), GlyphError>(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    fn pages(path: &Path) -> usize {
        Document::load(path).unwrap().get_pages().len()
    }

    fn png(dir: &Path, name: &str, size: u32) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut pixels = Vec::new();
        for index in 0..size * size {
            pixels.extend_from_slice(&[(index % 256) as u8, 120, 200]);
        }
        image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap())
            .write_image(&pixels, size, size, image::ExtendedColorType::Rgb8)
            .unwrap();
        path
    }

    #[test]
    fn tab_operations_preserve_page_counts() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("glyph-pdf-tabs-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let result = (|| -> Result<(), GlyphError> {
            let a = dir.join("a.pdf");
            let b = dir.join("b.pdf");
            images_to_pdf(&[&png(&dir, "a1.png", 8), &png(&dir, "a2.png", 8)], &a)?;
            images_to_pdf(&[&png(&dir, "b1.png", 8)], &b)?;
            assert_eq!(pages(&a), 2);

            let merged = dir.join("merged.pdf");
            merge(
                &[a.to_string_lossy().into(), b.to_string_lossy().into()],
                &merged,
            )?;
            assert_eq!(pages(&merged), 3);

            let per_page = dir.join("split");
            std::fs::create_dir_all(&per_page)?;
            assert_eq!(split(&merged, &per_page)?.len(), 3);
            assert_eq!(pages(&per_page.join("merged-p2.pdf")), 1);

            let ranges = dir.join("ranges");
            std::fs::create_dir_all(&ranges)?;
            let groups = split_ranges(&merged, "1-2", &ranges)?;
            assert_eq!(groups.len(), 1);
            assert_eq!(pages(Path::new(&groups[0])), 2);

            let rotated = dir.join("rotated.pdf");
            rotate(&merged, "1", 90, &rotated)?;
            assert_eq!(pages(&rotated), 3);

            let deleted = dir.join("deleted.pdf");
            delete(&merged, "2", &deleted)?;
            assert_eq!(pages(&deleted), 2);

            assert!(extract_text(&merged).is_ok());

            let images = dir.join("images");
            std::fs::create_dir_all(&images)?;
            let exported = to_images(&merged, "", 96, "png", &images)?;
            assert_eq!(exported.len(), 3);
            assert!(exported.iter().all(|path| std::fs::metadata(path).is_ok()));
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    fn blank_pdf(dir: &Path, sizes: &[(u32, u32)]) -> std::path::PathBuf {
        let mut sources = Vec::new();
        for (index, (width, height)) in sizes.iter().enumerate() {
            let path = dir.join(format!("blank-{index}.png"));
            let pixels = vec![255u8; (*width * *height * 3) as usize];
            image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap())
                .write_image(&pixels, *width, *height, image::ExtendedColorType::Rgb8)
                .unwrap();
            sources.push(path);
        }
        let out = dir.join(format!("blank-{}.pdf", sizes.len()));
        let refs = sources
            .iter()
            .map(|path| path.as_path())
            .collect::<Vec<_>>();
        images_to_pdf(&refs, &out).unwrap();
        out
    }

    fn render_rgb(path: &Path, page: usize, dpi: u32) -> image::RgbImage {
        let mut renderer = pdf_oxide::api::Pdf::open(path).unwrap();
        let options = pdf_oxide::rendering::RenderOptions::with_dpi(dpi);
        let rendered = renderer.render_page_with_options(page, &options).unwrap();
        image::load_from_memory(rendered.as_bytes())
            .unwrap()
            .to_rgb8()
    }

    fn test_dir(tag: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("glyph-pdf-{tag}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn organize_reorders_and_duplicates_pages() {
        let dir = test_dir("org");
        let result = (|| -> Result<(), GlyphError> {
            let src = blank_pdf(&dir, &[(60, 80), (100, 120), (70, 110)]);
            let out = dir.join("org.pdf");
            organize(&src, "2,1,2", &out)?;
            let doc = Document::load(&out).map_err(e)?;
            assert_eq!(doc.get_pages().len(), 3);
            let sizes: Vec<(f32, f32)> = doc
                .get_pages()
                .values()
                .map(|id| {
                    let (x0, y0, x1, y1) = page_box(&doc, *id);
                    (x1 - x0, y1 - y0)
                })
                .collect();
            assert_eq!(sizes, [(100.0, 120.0), (60.0, 80.0), (100.0, 120.0)]);
            assert!(organize(&src, "4", &out).is_err());
            assert!(organize(&src, "", &out).is_err());
            // 渲染验证页树有效
            let rendered = render_rgb(&out, 1, 72);
            assert!(rendered.width() > 0 && rendered.height() > 0);
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn compress_levels_produce_smaller_valid_pdfs() {
        let dir = test_dir("comp");
        let result = (|| -> Result<(), GlyphError> {
            let path = dir.join("noise.png");
            let (w, h) = (400u32, 500u32);
            let mut pixels = Vec::with_capacity((w * h * 3) as usize);
            let mut seed = 0x1234_5678u32;
            for _ in 0..w * h {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                pixels.push((seed & 0xff) as u8);
                pixels.push(((seed >> 8) & 0xff) as u8);
                pixels.push(((seed >> 16) & 0xff) as u8);
            }
            image::codecs::png::PngEncoder::new(std::fs::File::create(&path).unwrap())
                .write_image(&pixels, w, h, image::ExtendedColorType::Rgb8)
                .unwrap();
            let src = dir.join("src.pdf");
            images_to_pdf(&[&path], &src)?;
            let before = std::fs::metadata(&src).unwrap().len();
            for level in ["lossless", "balanced", "extreme"] {
                let out = dir.join(format!("{level}.pdf"));
                let (b, a) = compress(&src, level, &out)?;
                assert_eq!(b, before);
                assert!(out.is_file());
                assert_eq!(pages(&out), 1);
                assert!(a > 0);
                if level == "balanced" || level == "extreme" {
                    assert!(a < before, "{level}: {a} !< {before}");
                }
                let rendered = render_rgb(&out, 0, 72);
                assert!(rendered.pixels().any(|p| p.0 != [255, 255, 255]));
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn watermark_stamps_visible_ink() {
        let dir = test_dir("wm");
        let result = (|| -> Result<(), GlyphError> {
            let src = blank_pdf(&dir, &[(300, 400)]);
            let out = dir.join("wm.pdf");
            watermark(&src, "机密 DRAFT", 0, 60, [220, 0, 0], 45.0, &out)?;
            assert_eq!(pages(&out), 1);
            let rendered = render_rgb(&out, 0, 96);
            assert!(
                rendered
                    .pixels()
                    .any(|p| i32::from(p.0[0]) - i32::from(p.0[1]) > 25),
                "watermark ink missing"
            );
            let doc = Document::load(&out).map_err(e)?;
            let id = doc.get_pages()[&1];
            let content = String::from_utf8_lossy(&doc.get_page_content(id).unwrap()).to_string();
            assert!(content.contains("/GlyphWm Do"));
            assert!(watermark(&src, "  ", 0, 30, [0, 0, 0], 0.0, &out).is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn page_numbers_draw_text_on_selected_pages() {
        let dir = test_dir("pn");
        let result = (|| -> Result<(), GlyphError> {
            let src = blank_pdf(&dir, &[(300, 400), (300, 400)]);
            let out = dir.join("pn.pdf");
            add_page_numbers(&src, "", 1, 0, 1, &out)?;
            assert_eq!(pages(&out), 2);
            let doc = Document::load(&out).map_err(e)?;
            let c1 = String::from_utf8_lossy(&doc.get_page_content(doc.get_pages()[&1]).unwrap())
                .to_string();
            let c2 = String::from_utf8_lossy(&doc.get_page_content(doc.get_pages()[&2]).unwrap())
                .to_string();
            assert!(c1.contains("(1 / 2) Tj"), "{c1}");
            assert!(c2.contains("(2 / 2) Tj"), "{c2}");
            let rendered = render_rgb(&out, 0, 96);
            assert!(rendered.pixels().any(|p| p.0 != [255, 255, 255]));

            let subset = dir.join("pn-subset.pdf");
            add_page_numbers(&src, "2", 0, 1, 5, &subset)?;
            let doc = Document::load(&subset).map_err(e)?;
            let c2 = String::from_utf8_lossy(&doc.get_page_content(doc.get_pages()[&2]).unwrap())
                .to_string();
            assert!(c2.contains("(5) Tj"), "{c2}");
            let c1 = String::from_utf8_lossy(&doc.get_page_content(doc.get_pages()[&1]).unwrap())
                .to_string();
            assert!(!c1.contains("GlyphPageNum"), "{c1}");
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn crop_sets_cropbox_and_validates_margins() {
        let dir = test_dir("crop");
        let result = (|| -> Result<(), GlyphError> {
            let src = blank_pdf(&dir, &[(200, 300), (200, 300)]);
            let out = dir.join("crop.pdf");
            crop(&src, "1", [20.0, 10.0, 5.0, 15.0], &out)?;
            let doc = Document::load(&out).map_err(e)?;
            let id = doc.get_pages()[&1];
            let page = doc.get_dictionary(id).map_err(e)?;
            let arr = page.get(b"CropBox").map_err(e)?.as_array().map_err(e)?;
            let vals: Vec<f32> = arr.iter().map(|o| o.as_float().unwrap()).collect();
            assert_eq!(vals, [5.0, 10.0, 185.0, 280.0]);
            let id2 = doc.get_pages()[&2];
            let (x0, y0, x1, y1) = page_box(&doc, id2);
            assert_eq!((x0, y0, x1, y1), (0.0, 0.0, 200.0, 300.0));
            assert!(crop(&src, "1", [0.0; 4], &out).is_err());
            assert!(crop(&src, "1", [300.0, 0.0, 0.0, 0.0], &out).is_err());
            assert!(parse_crop_margin("").unwrap() == 0.0);
            assert!(parse_crop_margin(" 12.5 ").unwrap() == 12.5);
            assert!(parse_crop_margin("-1").is_err());
            assert!(parse_crop_margin("abc").is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn protect_then_unlock_round_trips() {
        let dir = test_dir("enc");
        let result = (|| -> Result<(), GlyphError> {
            let src = dir.join("plain.pdf");
            images_to_pdf(&[&png(&dir, "p.png", 40)], &src)?;
            let enc = dir.join("enc.pdf");
            protect(&src, "s3cret", &enc)?;
            let loaded = Document::load(&enc).map_err(e)?;
            assert!(loaded.is_encrypted());
            let mut wrong = Document::load(&enc).map_err(e)?;
            assert!(wrong.decrypt("wrong").is_err());
            let dec = dir.join("dec.pdf");
            unlock(&enc, "s3cret", &dec)?;
            let plain = Document::load(&dec).map_err(e)?;
            assert!(!plain.is_encrypted());
            assert_eq!(plain.get_pages().len(), 1);
            let rendered = render_rgb(&dec, 0, 72);
            assert!(rendered.pixels().any(|p| p.0 != [255, 255, 255]));
            assert!(unlock(&src, "", &dec).is_err());
            assert!(protect(&src, "", &enc).is_err());
            assert!(protect(&enc, "x", &enc).is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    fn text_pdf(dir: &Path, name: &str, page_lines: &[&[&str]]) -> std::path::PathBuf {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let font_id = doc.add_object(Object::Dictionary(font));
        let mut kids = Vec::new();
        for lines in page_lines {
            let mut content = String::from("BT\n/F1 14 Tf\n");
            let mut y = 720;
            for line in *lines {
                content.push_str(&format!(
                    "1 0 0 1 72 {y} Tm ({}) Tj\n",
                    escape_pdf_text(line)
                ));
                y -= 22;
            }
            content.push_str("ET\n");
            let content_id = doc.add_object(Object::Stream(lopdf::Stream::new(
                Dictionary::new(),
                content.into_bytes(),
            )));
            let mut resources = Dictionary::new();
            let mut fonts = Dictionary::new();
            fonts.set("F1", Object::Reference(font_id));
            resources.set("Font", Object::Dictionary(fonts));
            let page_id = doc.new_object_id();
            let mut page = Dictionary::new();
            page.set("Type", Object::Name(b"Page".to_vec()));
            page.set("Parent", Object::Reference(pages_id));
            page.set(
                "MediaBox",
                Object::Array(vec![
                    Object::Integer(0),
                    Object::Integer(0),
                    Object::Integer(612),
                    Object::Integer(792),
                ]),
            );
            page.set("Resources", Object::Dictionary(resources));
            page.set("Contents", Object::Reference(content_id));
            doc.objects.insert(page_id, Object::Dictionary(page));
            kids.push(Object::Reference(page_id));
        }
        let mut pages_dict = Dictionary::new();
        pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
        pages_dict.set("Kids", Object::Array(kids));
        pages_dict.set("Count", Object::Integer(page_lines.len() as i64));
        doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
        let catalog_id = doc.new_object_id();
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference(pages_id));
        doc.objects.insert(catalog_id, Object::Dictionary(catalog));
        doc.trailer.set("Root", Object::Reference(catalog_id));
        let path = dir.join(name);
        doc.save(&path).unwrap();
        path
    }

    #[test]
    fn markdown_converts_headings_lists_and_paragraphs() {
        let dir = test_dir("md");
        let result = (|| -> Result<(), GlyphError> {
            let src = text_pdf(
                &dir,
                "doc.pdf",
                &[
                    &[
                        "Project Report",
                        "This is the first paragraph",
                        "continued on next line.",
                        "- First point",
                        "- Second point",
                        "1. Introduction",
                        "Body text after heading.",
                    ],
                    &["SECOND PAGE TITLE", "Another paragraph here."],
                ],
            );
            let markdown = to_markdown(&src)?;
            assert!(markdown.starts_with("# Project Report\n\n"), "{markdown}");
            assert!(
                markdown.contains("This is the first paragraph continued on next line."),
                "{markdown}"
            );
            assert!(markdown.contains("- First point"), "{markdown}");
            assert!(markdown.contains("- Second point"), "{markdown}");
            assert!(markdown.contains("## 1. Introduction"), "{markdown}");
            assert!(markdown.contains("Body text after heading."), "{markdown}");
            assert!(
                markdown.contains("\n\n---\n\n## SECOND PAGE TITLE\n\nAnother paragraph here."),
                "{markdown}"
            );
            assert!(to_markdown(&dir.join("missing.pdf")).is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn repair_rebuilds_page_tree_and_prunes_orphans() {
        let dir = test_dir("repair");
        let result = (|| -> Result<(), GlyphError> {
            let src = blank_pdf(&dir, &[(40, 60), (50, 70)]);
            let mut doc = Document::load(&src).map_err(e)?;
            let pages_id = doc
                .catalog()
                .map_err(e)?
                .get(b"Pages")
                .map_err(e)?
                .as_reference()
                .map_err(e)?;
            doc.get_dictionary_mut(pages_id)
                .map_err(e)?
                .set("Count", Object::Integer(99));
            let orphan = doc.add_object(Object::Integer(7));
            let broken = dir.join("broken.pdf");
            doc.save(&broken).map_err(e)?;

            let out = dir.join("repaired.pdf");
            repair(&broken, &out)?;
            let fixed = Document::load(&out).map_err(e)?;
            assert_eq!(fixed.get_pages().len(), 2);
            let new_pages_id = fixed
                .catalog()
                .map_err(e)?
                .get(b"Pages")
                .map_err(e)?
                .as_reference()
                .map_err(e)?;
            let count = fixed
                .get_dictionary(new_pages_id)
                .map_err(e)?
                .get(b"Count")
                .map_err(e)?
                .as_i64()
                .map_err(e)?;
            assert_eq!(count, 2);
            assert!(!fixed.objects.contains_key(&orphan));
            let rendered = render_rgb(&out, 1, 72);
            assert!(rendered.width() > 0 && rendered.height() > 0);
            assert!(repair(&dir.join("missing.pdf"), &out).is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    #[test]
    fn compare_pages_extracts_both_documents() {
        let dir = test_dir("cmp");
        let result = (|| -> Result<(), GlyphError> {
            let a = text_pdf(
                &dir,
                "a.pdf",
                &[&["Alpha report", "Same line"], &["Second page A"]],
            );
            let b = text_pdf(&dir, "b.pdf", &[&["Alpha report", "Changed line"]]);
            let (left, right) = compare_pages(&a, &b)?;
            assert_eq!(left.len(), 2);
            assert_eq!(right.len(), 1);
            assert!(left[0].contains("Alpha report"), "{:?}", left[0]);
            assert!(left[0].contains("Same line"), "{:?}", left[0]);
            assert!(right[0].contains("Changed line"), "{:?}", right[0]);
            assert!(left[1].contains("Second page A"), "{:?}", left[1]);
            assert!(compare_pages(&a, &dir.join("missing.pdf")).is_err());
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }
}
