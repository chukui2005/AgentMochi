use super::*;
use image::{ImageEncoder, Rgba, codecs::webp::WebPEncoder};
use serde_json::json;

// Synthetic codec fixtures, no character artwork.
fn sample(n: u8) -> RgbaImage {
    RgbaImage::from_pixel(SIZE, SIZE, Rgba([n, 40, 80, 255]))
}
fn apng(path: &Path) {
    let mut encoder = png::Encoder::new(fs::File::create(path).unwrap(), SIZE, SIZE);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_animated(FRAMES, 1).unwrap();
    let mut writer = encoder.write_header().unwrap();
    for n in 0..30 {
        writer.write_image_data(sample(n).as_raw()).unwrap();
    }
    writer.finish().unwrap();
}
fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend(tag);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}
fn webp(path: &Path) {
    let mut body = b"WEBP".to_vec();
    chunk(&mut body, b"VP8X", &[2, 0, 0, 0, 239, 0, 0, 239, 0, 0]);
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 1, 0]);
    for n in 0..30 {
        let mut encoded = Vec::new();
        WebPEncoder::new_lossless(&mut encoded)
            .write_image(
                sample(n).as_raw(),
                SIZE,
                SIZE,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        let mut frame = vec![0, 0, 0, 0, 0, 0, 239, 0, 0, 239, 0, 0, 167, 0, 0, 2];
        frame.extend(&encoded[12..]);
        chunk(&mut body, b"ANMF", &frame);
    }
    let mut file = Vec::new();
    chunk(&mut file, b"RIFF", &body);
    fs::write(path, file).unwrap();
}
#[test]
fn formats_switch_and_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    apng(&root.join("motion.png"));
    webp(&root.join("motion.webp"));
    let mut sheet = RgbaImage::new(SIZE * 6, SIZE * 5);
    let mut files = vec![];
    for i in 0..30 {
        let file = format!("frame{i}.png");
        let pixels = sample(i as u8);
        pixels.save(root.join(&file)).unwrap();
        files.push(file);
        image::imageops::replace(&mut sheet, &pixels, (i % 6) * 240, (i / 6) * 240);
    }
    sheet.save(root.join("sheet.png")).unwrap();
    let manifest = root.join("skin.json");
    let mut spec = json!({"version":1,"name":"Test","author":"Tests",
        "warning":{"kind":"sequence","files":files},
        "depleted":{"kind":"sheet","file":"sheet.png"},
        "predicted":{"kind":"apng","file":"motion.png"}});
    let save = |s: &serde_json::Value| fs::write(&manifest, s.to_string()).unwrap();
    save(&spec);
    let provider = Provider::Deepseek;
    install(root, provider, &manifest).unwrap();
    let dest = target(root, provider);
    let first = fs::read(&dest).unwrap();
    let stride = 240 * 240 * 4;
    let len = 20 + 30 * stride;
    assert_eq!(first.len(), 3 * len);
    for clip in first.chunks_exact(len) {
        assert_eq!(crc32fast::hash(&clip[4..]).to_le_bytes(), clip[..4]);
        for n in 0..30 {
            assert_eq!(
                clip[20 + n * stride..24 + n * stride],
                [80, 40, n as u8, 255]
            );
        }
    }
    spec["predicted"] = json!({"kind":"webp","file":"motion.webp"});
    spec["warning"]["files"].as_array_mut().unwrap().reverse();
    save(&spec);
    install(root, provider, &manifest).unwrap();
    let second = fs::read(&dest).unwrap();
    assert_eq!(second[22], 29);
    assert_eq!(second[2 * len..], first[2 * len..]);
    assert!(!target(root, Provider::Kimi).exists());
    fs::write(root.join("motion.webp"), b"broken").unwrap();
    assert!(install(root, provider, &manifest).is_err());
    assert!(fs::read(&dest).unwrap() == second);
    reset(root, provider).unwrap();
    assert!(!dest.exists());
}
#[test]
fn rejects_invalid_paths_and_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in [
        "../outside.png",
        r"C:\file.png",
        "NUL.png",
        "a:b.png",
        "x/y.png",
        "https://host/a.png",
    ] {
        assert!(asset(root, name, ".png").is_err());
    }
    sample(1).save(root.join("short.png")).unwrap();
    assert!(
        clip(
            &mut Vec::new(),
            root,
            Clip::Sheet {
                file: "short.png".into()
            }
        )
        .is_err()
    );
    assert!(clip(&mut Vec::new(), root, Clip::Sequence { files: vec![] }).is_err());
    assert!(frame(&mut Vec::new(), RgbaImage::new(241, 240)).is_err());
}

#[test]
fn hd_rejects_bad_frames_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let p = Provider::Deepseek;
    fs::create_dir(root.join("skins")).unwrap();
    fs::write(target(root, p), b"previous").unwrap();
    let clip = json!({"kind":"sequence","files":vec!["a.png";60]});
    let mut spec = json!({"version":2,"name":"Test","author":"Tests","master_size":1024,"duration_ms":5000,"frame_count":60,
    "warning":clip,"depleted":clip,"predicted":clip});
    sample(1).save(root.join("a.png")).unwrap();
    let file = root.join("skin.json");
    for size in [767, 1025, 1024] {
        spec["master_size"] = json!(size);
        fs::write(&file, spec.to_string()).unwrap();
        assert!(install(root, p, &file).is_err());
        assert_eq!(fs::read(target(root, p)).unwrap(), b"previous");
    }
}
