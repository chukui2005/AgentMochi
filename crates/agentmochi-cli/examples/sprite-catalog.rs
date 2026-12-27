//! Offline release check. Optionally refresh the small built-in portraits.
use agentmochi_core::sprites::{Pack, Problem, Transfer, store};
use agentmochi_windows::hd::{Reader, SIDE, TOTAL, verify_download};
use image::{RgbaImage, imageops};
use std::{error::Error, fs::File, io, path::PathBuf};

fn portrait(pack: Pack, frame: Vec<u8>) -> RgbaImage {
    let image = RgbaImage::from_raw(SIDE, SIDE, frame).unwrap();
    let (x, y, size) = match pack {
        Pack::Grok => (111, 14, 142),
        Pack::Gemini => (90, 8, 154),
        Pack::Doubao => (86, 9, 156),
        Pack::Qwen => (96, 6, 154),
        Pack::ChatGpt => (76, 9, 182),
        _ => (74, 0, 188),
    };
    // Filter premultiplied BGRA, then convert to straight-alpha RGBA for PNG.
    let area = imageops::crop_imm(&image, x, y, size, size).to_image();
    let mut small = imageops::resize(&area, 72, 72, imageops::FilterType::Lanczos3);
    for px in small.pixels_mut() {
        px.0.swap(0, 2);
        let a = u32::from(px.0[3]);
        for c in &mut px.0[..3] {
            *c = (u32::from(*c) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    small
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let dir = args
        .next()
        .ok_or("Expected pack directory and optional portrait directory")?;
    let output = args.next();
    if let Some(out) = &output {
        std::fs::create_dir_all(out)?;
    }
    let tmp = tempfile::tempdir()?;
    for pack in Pack::ALL {
        let info = pack.info();
        // Feed a local fixture through the same writer, verifier and playback
        // reader as the settings UI. No network or user profile is involved.
        store::install(
            tmp.path(),
            pack,
            &Transfer::default(),
            || File::open(dir.join(pack.filename())).map_err(|_| Problem::Storage),
            verify_download,
        )?;
        assert_eq!(
            store::inspect(tmp.path(), pack, true)?.state,
            store::State::Installed
        );
        let mut reader = Reader::open(store::playback(tmp.path(), pack).ok_or(Problem::Invalid)?)?;
        assert_eq!(reader.version(), 3);
        for i in 0..TOTAL {
            let frame = reader.frame(i)?;
            assert!(frame.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
            assert!(frame.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
            if i == 0
                && let Some(out) = &output
            {
                portrait(pack, frame).save(out.join(format!("{}.png", info.id)))?;
            }
        }
        drop(reader);
        store::install::<io::Empty>(
            tmp.path(),
            pack,
            &Transfer::default(),
            || panic!("duplicate read"),
            verify_download,
        )?;
        store::remove(tmp.path(), pack)?;
        assert!(store::playback(tmp.path(), pack).is_none());
        println!("{} {} {} {TOTAL}", pack.filename(), info.bytes, info.sha256);
    }
    Ok(())
}
