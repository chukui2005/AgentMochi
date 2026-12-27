//! No file, account, or network access. Textures live only in the settings context.
use agentmochi_core::sprites::Pack;
use agentmochi_ui::egui::{ColorImage, Context, Id, TextureHandle, TextureOptions};
use std::io::Cursor;

const SIDE: usize = 72;
fn data(pack: Pack) -> &'static [u8] {
    match pack {
        Pack::Claude => include_bytes!("../../assets/sprites/claude_code.png"),
        Pack::ChatGpt => include_bytes!("../../assets/sprites/codex.png"),
        Pack::DeepSeek => include_bytes!("../../assets/sprites/deepseek.png"),
        Pack::Kimi => include_bytes!("../../assets/sprites/kimi.png"),
        Pack::Grok => include_bytes!("../../assets/sprites/grok.png"),
        Pack::Gemini => include_bytes!("../../assets/sprites/gemini.png"),
        Pack::Doubao => include_bytes!("../../assets/sprites/doubao.png"),
        Pack::Qwen => include_bytes!("../../assets/sprites/qwen.png"),
    }
}

fn decode(pack: Pack) -> Option<ColorImage> {
    let mut reader = png::Decoder::new(Cursor::new(data(pack)))
        .read_info()
        .ok()?;
    let mut bytes = vec![0; SIDE * SIDE * 4];
    let info = reader.next_frame(&mut bytes).ok()?;
    if info.width != SIDE as u32
        || info.height != SIDE as u32
        || info.color_type != png::ColorType::Rgba
        || info.bit_depth != png::BitDepth::Eight
    {
        return None;
    }
    Some(ColorImage::from_rgba_unmultiplied([SIDE; 2], &bytes))
}

pub fn get(ctx: &Context, pack: Pack) -> Option<TextureHandle> {
    let id = Id::new(("sprite-portrait", pack.info().id));
    if let Some(existing) = ctx.data_mut(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(existing);
    }
    let texture = ctx.load_texture(pack.info().id, decode(pack)?, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_offline_catalog_within_budget_and_cached_per_settings_context() {
        let ctx = Context::default();
        assert!(Pack::ALL.into_iter().map(|p| data(p).len()).sum::<usize>() <= 160 * 1024);
        for p in Pack::ALL {
            let handle = get(&ctx, p).unwrap();
            assert_eq!(handle.size(), [SIDE; 2]);
            assert_eq!(get(&ctx, p).unwrap().id(), handle.id());
            let img = decode(p).unwrap();
            assert!(img.pixels.iter().any(|px| px.a() == 0));
            assert!(img.pixels.iter().any(|px| px.a() == 255));
        }
    }
}
