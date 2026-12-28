//! Read-only views of the installed system fonts, shared across temporary windows.
use egui::{FontData, FontDefinitions, FontFamily};
use std::{
    ffi::OsString,
    fs::File,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::null,
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ},
    System::{
        Memory::{CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY},
        SystemInformation::GetWindowsDirectoryW,
    },
};

fn directory() -> Option<PathBuf> {
    let mut buf = [0; 261];
    let len = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len])).join("Fonts"))
}

fn system_face(path: &Path) -> Option<FontData> {
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)
        .ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if !(1..=isize::MAX as usize).contains(&len) {
        return None;
    }
    // Only fixed files in the Windows font directory. The file denies concurrent
    // writers. Keep that handle and its read-only view for the process lifetime
    // (OnceLock below), even if Windows replaces the file under its original name.
    // Closing the mapping handle does not invalidate a successfully mapped view.
    let address = unsafe {
        let mapping = CreateFileMappingW(file.as_raw_handle(), null(), PAGE_READONLY, 0, 0, null());
        if mapping.is_null() {
            return None;
        }
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len);
        CloseHandle(mapping);
        view.Value
    };
    if address.is_null() {
        return None;
    }
    std::mem::forget(file);
    // SAFETY: the read-only view above covers exactly len bytes and never unmaps.
    Some(FontData::from_static(unsafe {
        std::slice::from_raw_parts(address.cast(), len)
    }))
}

pub fn definitions() -> FontDefinitions {
    static FONTS: OnceLock<FontDefinitions> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = FontDefinitions::empty();
            let dir = directory().unwrap_or_else(|| PathBuf::from(r"C:\Windows\Fonts"));
            for alternatives in [
                &["SegUIVar.ttf", "segoeui.ttf", "arial.ttf"][..],
                &["msyh.ttc", "msyh.ttf", "msjh.ttc", "simsun.ttc"][..],
                &["seguisym.ttf"][..],
            ] {
                for &name in alternatives {
                    let path = dir.join(name);
                    if let Some(mut face) = system_face(&path)
                        .or_else(|| std::fs::read(path).ok().map(FontData::from_owned))
                    {
                        // The second face in the Windows YaHei collection is
                        // Microsoft YaHei UI. Single-face installs stay at zero.
                        if name == "msyh.ttc"
                            && face.font.starts_with(b"ttcf")
                            && face
                                .font
                                .get(8..12)
                                .is_some_and(|n| n > 1u32.to_be_bytes().as_slice())
                        {
                            face.index = 1;
                        }
                        fonts.font_data.insert(name.into(), face.into());
                        for family in [FontFamily::Proportional, FontFamily::Monospace] {
                            fonts.families.entry(family).or_default().push(name.into());
                        }
                        break;
                    }
                }
            }
            fonts
        })
        .clone()
}

#[test]
fn windows_faces_are_shared_between_windows() {
    let a = definitions();
    let b = definitions();
    assert!(!a.font_data.is_empty());
    for (name, font) in a.font_data {
        assert!(std::sync::Arc::ptr_eq(&font, &b.font_data[&name]));
    }
}
