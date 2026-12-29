use crate::{interact::SpriteSource, wide};
use agentmochi_core::{accounts::provider_key, alerts::EventKind, model::Provider};
use std::{
    mem::size_of,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    ptr::null,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{Controls::Dialogs::*, WindowsAndMessaging::*},
};

fn pick(hwnd: HWND) -> Option<String> {
    pick_file(hwnd, "AgentMochi (skin.json)\0skin.json\0")
}

pub(super) fn pick_file(hwnd: HWND, file_filter: &str) -> Option<String> {
    let filter = wide(file_filter);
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

pub(super) enum LocalSkin {
    Import(String),
    Restore,
}

const ACTIONS: usize = 5;
fn entries(en: bool) -> Vec<(SpriteSource, &'static str)> {
    let mut entries: Vec<_> = Provider::ALL
        .iter()
        .map(|service| {
            let name = match service {
                Provider::GithubCopilot => "GitHub Copilot",
                Provider::ClaudeCode => "Claude Code",
                Provider::Cursor => "Cursor · Grok",
                Provider::Codex => "Codex · ChatGPT",
                Provider::Deepseek => "DeepSeek",
                Provider::Kimi => "Kimi",
                Provider::Glm => "GLM",
                Provider::Siliconflow => "SiliconFlow",
                Provider::Openrouter => "OpenRouter",
            };

            (SpriteSource::Service(*service), name)
        })
        .collect();
    entries.extend([
        (
            SpriteSource::Gemini,
            if en {
                "Gemini · Preview only"
            } else {
                "Gemini · 仅预览"
            },
        ),
        (
            SpriteSource::Doubao,
            if en {
                "Doubao · Preview only"
            } else {
                "豆包 · 仅预览"
            },
        ),
        (
            SpriteSource::Qwen,
            if en {
                "Qwen · Preview only"
            } else {
                "千问 · 仅预览"
            },
        ),
    ]);
    entries
}
pub(super) fn show(hwnd: HWND, en: bool, shared: &super::SettingsWindow, pos: (i32, i32)) {
    let entries = entries(en);
    let actions_text = if en {
        ["Warning · Yawn", "Depleted · Slump", "Forecast · Startle"]
    } else {
        ["预警 · 打哈欠", "耗尽 · 失力", "预测耗尽 · 惊讶"]
    };

    // Read-only previews remain available while the catalog is busy.
    let edit_flags = if shared.state.borrow().can_edit_local_skin() {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    let id = unsafe {
        for (i, (source, name)) in entries.iter().enumerate() {
            if i == Provider::ALL.len() {
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
            }
            let actions = CreatePopupMenu();
            if actions.is_null() {
                continue;
            }
            let base = i * ACTIONS + 1;
            for (j, label) in actions_text.iter().enumerate() {
                AppendMenuW(actions, MF_STRING, base + j, wide(label).as_ptr());
            }
            if matches!(source, SpriteSource::Service(_)) {
                AppendMenuW(actions, MF_SEPARATOR, 0, null());
                AppendMenuW(
                    actions,
                    edit_flags,
                    base + 3,
                    wide(if en {
                        "Import skin.json…"
                    } else {
                        "导入 skin.json…"
                    })
                    .as_ptr(),
                );
                AppendMenuW(
                    actions,
                    edit_flags,
                    base + 4,
                    wide(if en {
                        "Restore default…"
                    } else {
                        "恢复默认皮肤…"
                    })
                    .as_ptr(),
                );
            }
            if AppendMenuW(menu, MF_POPUP, actions as usize, wide(name).as_ptr()) == 0 {
                DestroyMenu(actions);
            }
        }

        let id = TrackPopupMenuEx(menu, TPM_RETURNCMD, pos.0, pos.1, hwnd, null());
        DestroyMenu(menu);
        id
    };

    let Some(index) = (id as usize).checked_sub(1) else {
        return;
    };
    let Some(&(source, name)) = entries.get(index / ACTIONS) else {
        return;
    };
    let action = index % ACTIONS;
    if let Some(&kind) = [EventKind::Sleepy, EventKind::Wilted, EventKind::Panic].get(action) {
        shared.preview(Some((
            source,
            kind,
            name.split(" · ").next().unwrap_or(name),
        )));
        return;
    }
    let SpriteSource::Service(service) = source else {
        return;
    };
    // Native menus and pickers can pump messages. Re-check the draft afterwards.
    let edit = match action {
        3 => {
            let Some(file) = pick(hwnd) else { return };
            LocalSkin::Import(file)
        }
        4 => LocalSkin::Restore,
        _ => return,
    };
    if !shared.visible() {
        return;
    }
    let mut draft = shared.state.borrow_mut();
    if draft.can_edit_local_skin() {
        match edit {
            LocalSkin::Import(_) => draft.sprites.apply_local(service, edit),
            LocalSkin::Restore => draft.restore = Some(service),
        }
    }
}

pub(super) fn apply(service: Provider, edit: LocalSkin) -> bool {
    let key = provider_key(service);
    std::env::current_exe()
        .and_then(|exe| {
            let mut cmd = Command::new(exe);
            cmd.creation_flags(0x08000000)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match edit {
                LocalSkin::Import(path) => cmd.args(["skin", "apply", key, &path]),
                LocalSkin::Restore => cmd.args(["skin", "reset", key]),
            };
            cmd.status()
        })
        .is_ok_and(|s| s.success())
}
