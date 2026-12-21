use crate::wide;
use agentmochi_core::{accounts::provider_key, model::Provider};
use std::{
    mem::size_of,
    os::windows::process::CommandExt,
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};

fn pick(hwnd: HWND) -> Option<String> {
    let filter = wide("AgentMochi (skin.json)\0skin.json\0");
    let mut path = vec![0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    String::from_utf16(&path[..path.iter().position(|v| *v == 0)?]).ok()
}

pub(super) fn show(hwnd: HWND, en: bool) {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }
    let mut bounds = Default::default();
    let id = unsafe {
        for (i, service) in Provider::ALL.iter().enumerate() {
            let actions = CreatePopupMenu();
            if actions.is_null() {
                continue;
            }
            AppendMenuW(
                actions,
                MF_STRING,
                i * 2 + 1,
                wide(if en {
                    "Import skin.json…"
                } else {
                    "导入 skin.json…"
                })
                .as_ptr(),
            );
            AppendMenuW(
                actions,
                MF_STRING,
                i * 2 + 2,
                wide(if en {
                    "Restore default…"
                } else {
                    "恢复默认皮肤…"
                })
                .as_ptr(),
            );
            let name = match service {
                Provider::GithubCopilot => "GitHub Copilot",
                Provider::ClaudeCode => "Claude Code",
                Provider::Cursor => "Cursor",
                Provider::Codex => "Codex",
                Provider::Deepseek => "DeepSeek",
                Provider::Kimi => "Kimi",
                Provider::Glm => "GLM",
                Provider::Siliconflow => "SiliconFlow",
                Provider::Openrouter => "OpenRouter",
            };
            if AppendMenuW(menu, MF_POPUP, actions as usize, wide(name).as_ptr()) == 0 {
                DestroyMenu(actions);
            }
        }
        GetWindowRect(GetDlgItem(hwnd, super::ID_SKIN_NOTE), &mut bounds);
        let id = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD,
            bounds.left,
            bounds.bottom,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        id
    };
    let Some(service) = Provider::ALL.get(id.wrapping_sub(1) as usize / 2) else {
        return;
    };
    let key = provider_key(*service);
    let title = wide(&format!("AgentMochi · {key}"));
    let path = if id % 2 == 1 {
        let Some(file) = pick(hwnd) else { return };
        Some(file)
    } else {
        if unsafe {
            MessageBoxW(
                hwnd,
                wide(if en {
                    "Restore the default skin for this service?"
                } else {
                    "恢复该服务的默认皮肤？"
                })
                .as_ptr(),
                title.as_ptr(),
                MB_OKCANCEL | MB_DEFBUTTON2,
            )
        } != IDOK
        {
            return;
        }
        None
    };
    std::thread::spawn(move || {
        let ok = std::env::current_exe()
            .and_then(|exe| {
                let mut cmd = Command::new(exe);
                cmd.creation_flags(0x08000000);
                if let Some(path) = path {
                    cmd.args(["skin", "apply", key, &path]);
                } else {
                    cmd.args(["skin", "reset", key]);
                }
                cmd.status()
            })
            .is_ok_and(|s| s.success());
        let msg = match (ok, en) {
            (true, true) => "Skin updated for the next alert.",
            (true, false) => "皮肤已更新，下次预警生效。",
            (false, true) => "Update failed. Check the files and write permissions.",
            _ => "换肤失败，请检查皮肤文件与写入权限。",
        };
        unsafe {
            MessageBoxW(
                null_mut(),
                wide(msg).as_ptr(),
                title.as_ptr(),
                if ok { MB_ICONINFORMATION } else { MB_ICONERROR },
            );
        }
    });
}
