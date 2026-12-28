//! Build-time Windows metadata. No image library is linked into the application.
#[path = "../agentmochi-ui/src/brand_geometry.rs"]
mod geometry;
use std::{env, fs, path::PathBuf, process::Command};

fn icon() -> Vec<u8> {
    let sizes = [16u8, 20, 24, 32, 40, 48, 64, 96];
    let mut index = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut images = Vec::new();
    for size in sizes {
        let side = u32::from(size);
        let mask = side.div_ceil(32) * 4 * side;
        let bytes = 40 + side * side * 4 + mask;
        index.extend([size, size, 0, 0, 1, 0, 32, 0]);
        index.extend(bytes.to_le_bytes());
        index.extend((6 + 16 * sizes.len() as u32 + images.len() as u32).to_le_bytes());
        for v in [
            40,
            side,
            side * 2,
            1 | (32 << 16),
            0,
            side * side * 4,
            0,
            0,
            0,
            0,
        ] {
            images.extend(v.to_le_bytes());
        }
        let shapes = geometry::parts(0.03, 0.03, 0.94, 0x111827, 0xffffff);
        let mut and_mask = vec![0u8; mask as usize];
        for y in (0..side).rev() {
            for x in 0..side {
                let mut hits = 0u32;
                let mut color = [0u32; 3];
                for i in 0..4 {
                    for j in 0..4 {
                        let px = (x as f32 + (i as f32 + 0.5) / 4.) / side as f32;
                        let py = (y as f32 + (j as f32 + 0.5) / 4.) / side as f32;
                        for &([a, b, w, h], r, rgb) in shapes.iter().rev() {
                            let dx = ((px - a - w * 0.5).abs() - (w * 0.5 - r)).max(0.);
                            let dy = ((py - b - h * 0.5).abs() - (h * 0.5 - r)).max(0.);
                            if dx * dx + dy * dy <= r * r {
                                hits += 1;
                                for (channel, value) in color.iter_mut().enumerate() {
                                    *value += (rgb >> (channel * 8)) & 255;
                                }
                                break;
                            }
                        }
                    }
                }
                images.extend(color.map(|c| (c / hits.max(1)) as u8));
                images.push(((hits * 255 + 8) / 16) as u8);
                if hits == 0 {
                    let row = (side - 1 - y) * side.div_ceil(32) * 4;
                    and_mask[(row + x / 8) as usize] |= 128 >> (x % 8);
                }
            }
        }
        images.extend(and_mask);
    }
    index.extend(images);
    index
}
fn compiler() -> PathBuf {
    let sdk = env::var_os("WindowsSdkDir").map(PathBuf::from).or_else(|| {
        env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Windows Kits/10"))
    });
    if let Some(root) = sdk
        && let Ok(versions) = fs::read_dir(root.join("bin"))
    {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        if let Some(path) = versions
            .flatten()
            .map(|d| d.path().join(arch).join("rc.exe"))
            .filter(|p| p.is_file())
            .max()
        {
            return path;
        }
    }
    "rc.exe".into()
}
pub fn embed() {
    println!("cargo::rerun-if-changed=win_resource.rs");
    println!("cargo::rerun-if-changed=../agentmochi-ui/src/brand_geometry.rs");
    println!("cargo::rerun-if-env-changed=WindowsSdkDir");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let v = env!("CARGO_PKG_VERSION");
    let numbers = v.replace('.', ",");
    let flags = if v.starts_with("0.0.") {
        "0x2L"
    } else {
        "0x0L"
    };
    let resource = format!(
        r#"1 ICON "mochi.ico"
1 VERSIONINFO
 FILEVERSION {numbers},0
 PRODUCTVERSION {numbers},0
 FILEFLAGSMASK 0x3fL
 FILEFLAGS {flags}
 FILEOS 0x40004L
 FILETYPE 0x1L
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileDescription", "AgentMochi\0"
   VALUE "FileVersion", "{v}\0"
   VALUE "ProductName", "AgentMochi\0"
   VALUE "ProductVersion", "{v}\0"
   VALUE "InternalName", "agentmochi\0"
   VALUE "OriginalFilename", "agentmochi.exe\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END"#
    );
    fs::write(dir.join("mochi.ico"), icon()).unwrap();
    fs::write(dir.join("agentmochi.rc"), resource).unwrap();
    let status = Command::new(compiler())
        .current_dir(&dir)
        .args(["/nologo", "/fo", "agentmochi.res", "agentmochi.rc"])
        .status()
        .expect("Windows SDK resource compiler");
    assert!(status.success(), "Windows resource generation failed");
    println!(
        "cargo::rustc-link-arg-bins={}",
        dir.join("agentmochi.res").display()
    );
}
