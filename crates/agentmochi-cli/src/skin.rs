//! Compile a skin outside the tray process. Commit all three states together.
use agentmochi_core::{accounts::provider_key, model::Provider};
use agentmochi_windows::hd;
use image::{
    AnimationDecoder, ImageDecoder, RgbaImage,
    codecs::{png::PngDecoder, webp::WebPDecoder},
};
use serde::Deserialize;
use std::{
    error::Error,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const SIZE: u32 = 240;
const FRAMES: u32 = 30;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Skin {
    version: u8,
    name: String,
    author: String,
    #[serde(default)]
    master_size: Option<u32>,
    #[serde(default)]
    frame_count: Option<usize>,
    #[serde(default)]
    duration_ms: Option<u32>,
    warning: Clip,
    depleted: Clip,
    predicted: Clip,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Clip {
    Sequence { files: Vec<String> },
    Sheet { file: String },
    Apng { file: String },
    Webp { file: String },
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return Err("拒绝重解析点".into());
    }
    if !meta.is_file() || meta.len() > max as u64 {
        return Err("皮肤文件过大或无效".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > max {
        return Err("皮肤文件过大".into());
    }
    Ok(data)
}

fn asset(dir: &Path, file: &str, ext: &str) -> Result<Cursor<Vec<u8>>> {
    let stem = file.strip_suffix(ext).ok_or("素材扩展名无效")?;
    if matches!(
        stem.to_ascii_uppercase().as_str(),
        "NUL" | "CON" | "PRN" | "AUX"
    ) || (stem.len() == 4
        && (stem.to_ascii_uppercase().starts_with("COM")
            || stem.to_ascii_uppercase().starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit())
        || stem.is_empty()
        || stem.len() > 80
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err("素材只能使用同目录的简单文件名".into());
    }
    Ok(Cursor::new(read(&dir.join(file), 12 * 1024 * 1024)?))
}

fn frame(out: &mut impl Write, mut rgba: RgbaImage) -> Result<()> {
    if rgba.dimensions() != (SIZE, SIZE) {
        return Err("单帧必须为 240 × 240".into());
    }
    premultiply(&mut rgba);
    out.write_all(rgba.as_raw())?;
    Ok(())
}
fn premultiply(rgba: &mut RgbaImage) {
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let premul = |x: u8| ((u16::from(x) * u16::from(a) + 127) / 255) as u8;
        pixel.0 = [premul(b), premul(g), premul(r), a];
    }
}

fn hd_clip(
    out: &mut hd::Writer<impl Write + std::io::Seek>,
    dir: &Path,
    source: Clip,
    size: u32,
) -> Result<()> {
    let Clip::Sequence { files } = source else {
        return Err("高清皮肤仅支持 PNG 序列".into());
    };
    if files.len() != hd::COUNT {
        return Err("每个高清动作需要 60 张源帧".into());
    }
    for file in files {
        let decoder = png(dir, &file)?;
        if decoder.dimensions() != (size, size)
            || decoder.is_apng()?
            || !decoder.color_type().has_alpha()
        {
            return Err("高清源帧尺寸、透明通道或类型不符".into());
        }
        let mut image = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
        premultiply(&mut image);
        let mut scaled = image::imageops::resize(
            &image,
            hd::SIDE,
            hd::SIDE,
            image::imageops::FilterType::Lanczos3,
        );
        for p in scaled.pixels_mut() {
            let a = p[3];
            for c in &mut p.0[..3] {
                *c = (*c).min(a)
            }
        }
        out.push(scaled.as_raw())?;
    }
    Ok(())
}

fn animated(out: &mut impl Write, mut frames: image::Frames<'_>) -> Result<()> {
    for _ in 0..FRAMES {
        frame(out, frames.next().ok_or("动画帧数不足")??.into_buffer())?;
    }
    if frames.next().is_some() {
        return Err("动画帧数过多".into());
    }
    Ok(())
}

fn png(dir: &Path, file: &str) -> Result<PngDecoder<Cursor<Vec<u8>>>> {
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(48 * 1024 * 1024);
    limits.max_image_width = Some(SIZE * FRAMES);
    limits.max_image_height = Some(SIZE * FRAMES);
    Ok(PngDecoder::with_limits(asset(dir, file, ".png")?, limits)?)
}

fn clip(out: &mut impl Write, dir: &Path, source: Clip) -> Result<()> {
    out.write_all(b"MCHI")?;
    for field in [1u16, SIZE as u16, SIZE as u16, 167, FRAMES as u16, 0] {
        out.write_all(&field.to_le_bytes())?;
    }
    match source {
        Clip::Sequence { files } => {
            if files.len() != FRAMES as usize {
                return Err("需要 30 张 PNG".into());
            }
            for file in files {
                let decoder = png(dir, &file)?;
                if decoder.dimensions() != (SIZE, SIZE) || decoder.is_apng()? {
                    return Err("序列帧尺寸或类型不符".into());
                }
                frame(
                    out,
                    image::DynamicImage::from_decoder(decoder)?.into_rgba8(),
                )?;
            }
        }
        Clip::Sheet { file } => {
            let decoder = png(dir, &file)?;
            let (w, h) = decoder.dimensions();
            let cell = (1..=SIZE)
                .find(|&side| w % side == 0 && h % side == 0 && (w / side) * (h / side) == FRAMES)
                .ok_or("精灵图须恰好包含 30 个边长不超过 240 的完整正方形格")?;
            if decoder.is_apng()? {
                return Err("精灵图须为静态 PNG".into());
            }
            let sheet = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
            let pad = i64::from((SIZE - cell) / 2);
            for y in (0..h).step_by(cell as usize) {
                for x in (0..w).step_by(cell as usize) {
                    let mut canvas = RgbaImage::new(SIZE, SIZE);
                    let tile = image::imageops::crop_imm(&sheet, x, y, cell, cell);
                    image::imageops::replace(&mut canvas, &*tile, pad, pad);
                    frame(out, canvas)?;
                }
            }
        }
        Clip::Apng { file } => {
            let decoder = png(dir, &file)?;
            if decoder.dimensions() != (SIZE, SIZE) || !decoder.is_apng()? {
                return Err("APNG 尺寸或类型不符".into());
            }
            animated(out, decoder.apng()?.into_frames())?;
        }
        Clip::Webp { file } => {
            let decoder = WebPDecoder::new(asset(dir, &file, ".webp")?)?;
            if decoder.dimensions() != (SIZE, SIZE) || !decoder.has_animation() {
                return Err("WebP 尺寸或类型不符".into());
            }
            animated(out, decoder.into_frames())?;
        }
    }
    Ok(())
}

fn target(root: &Path, provider: Provider) -> PathBuf {
    root.join("skins")
        .join(format!("{}.pack", provider_key(provider)))
}
pub fn install(root: &Path, provider: Provider, path: &Path) -> Result<()> {
    #[cfg(windows)]
    if matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if !matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return Err("请选择本地皮肤".into());
    }
    let skin: Skin = serde_json::from_slice(&read(path, 32768)?)?;
    if !matches!(skin.version, 1 | 2)
        || [&skin.name, &skin.author]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 160)
    {
        return Err("皮肤版本、名称或作者无效".into());
    }
    let dir = path.parent().ok_or("缺少皮肤目录")?;
    let dest = target(root, provider);
    let storage = dest.parent().unwrap();
    fs::create_dir_all(storage)?;
    let mut temp = tempfile::NamedTempFile::new_in(storage)?;
    let sources = [skin.warning, skin.depleted, skin.predicted];
    if skin.version == 2 {
        let size = skin
            .master_size
            .filter(|n| (768..=1024).contains(n))
            .ok_or("母版尺寸应为 768–1024")?;
        if skin.frame_count != Some(hd::COUNT) || skin.duration_ms != Some(5000) {
            return Err("高清动作必须为 60 帧、5000 毫秒".into());
        }
        let mut writer = hd::Writer::new(&mut temp)?;
        for source in sources {
            hd_clip(&mut writer, dir, source, size)?;
        }
        writer.finish()?;
    } else {
        if skin.master_size.is_some() || skin.frame_count.is_some() || skin.duration_ms.is_some() {
            return Err("旧版清单含有高清字段".into());
        }
        for source in sources {
            let mut data = Vec::new();
            clip(&mut data, dir, source)?;
            temp.write_all(&crc32fast::hash(&data).to_le_bytes())?;
            temp.write_all(&data)?;
        }
    }
    temp.as_file().sync_all()?;
    temp.persist(dest)?;
    Ok(())
}
pub fn reset(root: &Path, provider: Provider) -> Result<()> {
    match fs::remove_file(target(root, provider)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
