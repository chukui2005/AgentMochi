//! 当前用户登录自启项的读取、校验和切换。
//!
//! 只在用户主动点击菜单时写入 HKCU Run；同名的外来值不覆盖、不删除。

use std::{fmt, path::Path};

#[cfg(windows)]
use crate::wide;
#[cfg(windows)]
use std::ptr::{null, null_mut};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, REG_VALUE_TYPE,
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    },
};

pub const RUN_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE_NAME: &str = "AgentMochi";
/// Windows 启动项命令的保守上限（UTF-16 码元，含引号和 ` tray`）。
pub const MAX_COMMAND_UNITS: usize = 260;
#[cfg(windows)]
const MAX_REGISTRY_VALUE_BYTES: usize = 64 * 1024;
#[cfg(windows)]
const INVALID_VALUE_MARKER: &str = "<无法识别或非法的 Run 值>";

/// 严格解析 REG_SZ 字节：偶数长度、合法 UTF-16、单个末尾 NUL，无嵌入 NUL。
#[cfg(windows)]
pub(crate) fn decode_reg_sz(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let units: Vec<u16> = chunks
        .iter()
        .map(|chunk| u16::from_le_bytes(*chunk))
        .collect();
    let (&last, body) = units.split_last()?;
    if last != 0 || body.contains(&0) {
        return None;
    }
    String::from_utf16(body).ok()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartError {
    InvalidPath,
    PathNotUnicode,
    CommandTooLong { units: usize },
    Read(u32),
    Write(u32),
    Delete(u32),
    Conflict,
}

impl fmt::Display for AutostartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "当前程序路径无效，无法设置登录自启"),
            Self::PathNotUnicode => write!(f, "当前程序路径包含无法写入注册表的字符"),
            Self::CommandTooLong { units } => write!(
                f,
                "当前程序路径过长：启动命令 {units} 字符，超过上限 {MAX_COMMAND_UNITS} 字符，未写入注册表"
            ),
            Self::Read(code) => write!(f, "无法读取登录自启项（Windows 错误 {code}）"),
            Self::Write(code) => write!(f, "无法写入登录自启项（Windows 错误 {code}）"),
            Self::Delete(code) => write!(f, "无法删除登录自启项（Windows 错误 {code}）"),
            Self::Conflict => write!(
                f,
                "HKCU\\{RUN_KEY_PATH} 中已有同名值 {RUN_VALUE_NAME}，且不是当前程序的启动命令；未覆盖或删除该值"
            ),
        }
    }
}

impl std::error::Error for AutostartError {}

/// 生成带引号的绝对当前 exe 路径加 ` tray` 的启动命令。
pub fn autostart_command(exe: &Path) -> Result<String, AutostartError> {
    if !exe.is_absolute() {
        return Err(AutostartError::InvalidPath);
    }
    let path = exe.to_str().ok_or(AutostartError::PathNotUnicode)?;
    if path.is_empty()
        || path.contains('"')
        || path.contains('\0')
        || path.ends_with('\\')
        || path.ends_with('/')
    {
        return Err(AutostartError::InvalidPath);
    }
    let command = format!("\"{path}\" tray");
    let units = command.encode_utf16().count();
    if units > MAX_COMMAND_UNITS {
        return Err(AutostartError::CommandTooLong { units });
    }
    Ok(command)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartState {
    Disabled,
    Enabled,
    Foreign,
    Unreadable(AutostartError),
}

pub fn classify(existing: Option<&str>, expected: &str) -> AutostartState {
    match existing {
        None => AutostartState::Disabled,
        Some(value) if value == expected => AutostartState::Enabled,
        Some(_) => AutostartState::Foreign,
    }
}

pub trait RunKey {
    fn read(&self, name: &str) -> Result<Option<String>, AutostartError>;
    fn write(&self, name: &str, value: &str) -> Result<(), AutostartError>;
    fn delete(&self, name: &str) -> Result<(), AutostartError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutostartView {
    pub command: Result<String, AutostartError>,
    pub state: AutostartState,
}

/// 每次打开菜单时重新读取，保证菜单反映实际状态。
pub fn view(key: &impl RunKey, exe: &Path) -> AutostartView {
    match autostart_command(exe) {
        Ok(command) => {
            let state = match key.read(RUN_VALUE_NAME) {
                Ok(existing) => classify(existing.as_deref(), &command),
                Err(err) => AutostartState::Unreadable(err),
            };
            AutostartView {
                command: Ok(command),
                state,
            }
        }
        Err(err) => AutostartView {
            command: Err(err.clone()),
            state: AutostartState::Unreadable(err),
        },
    }
}

/// 仅在用户点击后调用：开启时写入当前命令，关闭时只删除与当前命令完全一致的值。
pub fn toggle(key: &impl RunKey, exe: &Path) -> Result<AutostartState, AutostartError> {
    let expected = autostart_command(exe)?;
    let existing = key.read(RUN_VALUE_NAME)?;
    match classify(existing.as_deref(), &expected) {
        AutostartState::Enabled => {
            key.delete(RUN_VALUE_NAME)?;
            Ok(AutostartState::Disabled)
        }
        AutostartState::Disabled => {
            key.write(RUN_VALUE_NAME, &expected)?;
            Ok(AutostartState::Enabled)
        }
        AutostartState::Foreign => Err(AutostartError::Conflict),
        AutostartState::Unreadable(err) => Err(err),
    }
}

/// 将登录自启设置为指定状态；同名外来值不覆盖、不删除。
pub fn set(key: &impl RunKey, exe: &Path, enabled: bool) -> Result<AutostartState, AutostartError> {
    let expected = autostart_command(exe)?;
    let existing = key.read(RUN_VALUE_NAME)?;
    match classify(existing.as_deref(), &expected) {
        AutostartState::Enabled => {
            if enabled {
                Ok(AutostartState::Enabled)
            } else {
                key.delete(RUN_VALUE_NAME)?;
                Ok(AutostartState::Disabled)
            }
        }
        AutostartState::Disabled => {
            if enabled {
                key.write(RUN_VALUE_NAME, &expected)?;
                Ok(AutostartState::Enabled)
            } else {
                Ok(AutostartState::Disabled)
            }
        }
        AutostartState::Foreign => Err(AutostartError::Conflict),
        AutostartState::Unreadable(err) => Err(err),
    }
}

/// 真实 HKCU Run 注册表后端；离线测试不调用。
#[cfg(windows)]
pub struct HkcuRun;

#[cfg(windows)]
impl RunKey for HkcuRun {
    fn read(&self, name: &str) -> Result<Option<String>, AutostartError> {
        unsafe {
            let subkey = wide(RUN_KEY_PATH);
            let mut hkey: HKEY = null_mut();
            let err = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            );
            if err == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if err != ERROR_SUCCESS {
                return Err(AutostartError::Read(err));
            }
            let name_w = wide(name);
            let mut ty: REG_VALUE_TYPE = 0;
            let mut len: u32 = 0;
            let err =
                RegQueryValueExW(hkey, name_w.as_ptr(), null(), &mut ty, null_mut(), &mut len);
            if err == ERROR_FILE_NOT_FOUND {
                RegCloseKey(hkey);
                return Ok(None);
            }
            if err != ERROR_SUCCESS {
                RegCloseKey(hkey);
                return Err(AutostartError::Read(err));
            }
            if ty != REG_SZ {
                RegCloseKey(hkey);
                return Ok(Some(INVALID_VALUE_MARKER.into()));
            }
            if len as usize > MAX_REGISTRY_VALUE_BYTES {
                RegCloseKey(hkey);
                return Ok(Some(INVALID_VALUE_MARKER.into()));
            }
            let mut buf = vec![0u8; len as usize];
            let mut len2 = len;
            let err = RegQueryValueExW(
                hkey,
                name_w.as_ptr(),
                null(),
                &mut ty,
                buf.as_mut_ptr(),
                &mut len2,
            );
            RegCloseKey(hkey);
            if err != ERROR_SUCCESS {
                return Err(AutostartError::Read(err));
            }
            if ty != REG_SZ || len2 as usize > buf.len() || !len2.is_multiple_of(2) {
                return Ok(Some(INVALID_VALUE_MARKER.into()));
            }
            match decode_reg_sz(&buf[..len2 as usize]) {
                Some(text) => Ok(Some(text)),
                None => Ok(Some(INVALID_VALUE_MARKER.into())),
            }
        }
    }

    fn write(&self, name: &str, value: &str) -> Result<(), AutostartError> {
        let units: Vec<u16> = value.encode_utf16().collect();
        if units.len() > MAX_COMMAND_UNITS {
            return Err(AutostartError::CommandTooLong { units: units.len() });
        }
        unsafe {
            let subkey = wide(RUN_KEY_PATH);
            let mut hkey: HKEY = null_mut();
            let err = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                null(),
                0,
                KEY_SET_VALUE,
                null(),
                &mut hkey,
                null_mut(),
            );
            if err != ERROR_SUCCESS {
                return Err(AutostartError::Write(err));
            }
            let name_w = wide(name);
            let mut data = units;
            data.push(0);
            let err = RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast::<u8>(),
                (data.len() * 2) as u32,
            );
            RegCloseKey(hkey);
            if err != ERROR_SUCCESS {
                return Err(AutostartError::Write(err));
            }
            Ok(())
        }
    }

    fn delete(&self, name: &str) -> Result<(), AutostartError> {
        unsafe {
            let subkey = wide(RUN_KEY_PATH);
            let mut hkey: HKEY = null_mut();
            let err = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if err == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if err != ERROR_SUCCESS {
                return Err(AutostartError::Delete(err));
            }
            let name_w = wide(name);
            let err = RegDeleteValueW(hkey, name_w.as_ptr());
            RegCloseKey(hkey);
            if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(AutostartError::Delete(err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap, path::PathBuf};

    #[derive(Default)]
    struct FakeRun {
        values: RefCell<HashMap<String, String>>,
        read_error: RefCell<Option<AutostartError>>,
        write_error: RefCell<Option<AutostartError>>,
        delete_error: RefCell<Option<AutostartError>>,
        writes: RefCell<Vec<(String, String)>>,
        deletes: RefCell<Vec<String>>,
    }

    impl FakeRun {
        fn with(name: &str, value: &str) -> Self {
            let fake = Self::default();
            fake.values
                .borrow_mut()
                .insert(name.to_string(), value.to_string());
            fake
        }
    }

    impl RunKey for FakeRun {
        fn read(&self, name: &str) -> Result<Option<String>, AutostartError> {
            if let Some(err) = self.read_error.borrow().clone() {
                return Err(err);
            }
            Ok(self.values.borrow().get(name).cloned())
        }

        fn write(&self, name: &str, value: &str) -> Result<(), AutostartError> {
            if let Some(err) = self.write_error.borrow().clone() {
                return Err(err);
            }
            self.writes
                .borrow_mut()
                .push((name.to_string(), value.to_string()));
            self.values
                .borrow_mut()
                .insert(name.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, name: &str) -> Result<(), AutostartError> {
            if let Some(err) = self.delete_error.borrow().clone() {
                return Err(err);
            }
            self.deletes.borrow_mut().push(name.to_string());
            self.values.borrow_mut().remove(name);
            Ok(())
        }
    }

    fn exe(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    #[test]
    fn command_quotes_absolute_exe_and_appends_tray() {
        let command =
            autostart_command(&exe(r"C:\Program Files\AgentMochi\agentmochi.exe")).unwrap();
        assert_eq!(
            command,
            r#""C:\Program Files\AgentMochi\agentmochi.exe" tray"#
        );
    }

    #[test]
    fn command_rejects_relative_invalid_and_overlong_paths() {
        assert_eq!(
            autostart_command(&exe(r"agentmochi.exe")),
            Err(AutostartError::InvalidPath)
        );
        assert_eq!(
            autostart_command(&exe(r#"C:\bad\"name\agentmochi.exe"#)),
            Err(AutostartError::InvalidPath)
        );
        assert_eq!(
            autostart_command(&exe(r"C:\folder\")),
            Err(AutostartError::InvalidPath)
        );
        let long = format!(r"C:\{}\agentmochi.exe", "a".repeat(250));
        assert!(matches!(
            autostart_command(&exe(&long)),
            Err(AutostartError::CommandTooLong { .. })
        ));
    }

    #[test]
    fn classify_distinguishes_absent_matching_and_foreign() {
        let expected = r#""C:\App\agentmochi.exe" tray"#;
        assert_eq!(classify(None, expected), AutostartState::Disabled);
        assert_eq!(classify(Some(expected), expected), AutostartState::Enabled);
        assert_eq!(
            classify(Some(r#""C:\Other\other.exe" tray"#), expected),
            AutostartState::Foreign
        );
    }

    #[test]
    fn toggle_enables_then_disables_only_own_command() {
        let fake = FakeRun::default();
        let exe = exe(r"C:\Agent Mochi\agentmochi.exe");
        assert_eq!(toggle(&fake, &exe).unwrap(), AutostartState::Enabled);
        let expected = autostart_command(&exe).unwrap();
        assert_eq!(fake.values.borrow().get(RUN_VALUE_NAME), Some(&expected));
        assert_eq!(toggle(&fake, &exe).unwrap(), AutostartState::Disabled);
        assert!(!fake.values.borrow().contains_key(RUN_VALUE_NAME));
        assert_eq!(fake.writes.borrow().len(), 1);
        assert_eq!(fake.deletes.borrow().len(), 1);
    }

    #[test]
    fn toggle_preserves_foreign_value_and_reports_conflict() {
        let foreign = r#""C:\Other\other.exe" tray"#;
        let fake = FakeRun::with(RUN_VALUE_NAME, foreign);
        let exe = exe(r"C:\AgentMochi\agentmochi.exe");
        assert_eq!(toggle(&fake, &exe), Err(AutostartError::Conflict));
        assert_eq!(
            fake.values.borrow().get(RUN_VALUE_NAME).map(String::as_str),
            Some(foreign)
        );
        assert!(fake.writes.borrow().is_empty());
        assert!(fake.deletes.borrow().is_empty());
        let view = view(&fake, &exe);
        assert_eq!(view.state, AutostartState::Foreign);
    }

    #[test]
    fn toggle_handles_read_write_and_delete_failures_without_partial_change() {
        let exe = exe(r"C:\AgentMochi\agentmochi.exe");
        let expected = autostart_command(&exe).unwrap();

        let read_fail = FakeRun::default();
        *read_fail.read_error.borrow_mut() = Some(AutostartError::Read(5));
        assert_eq!(toggle(&read_fail, &exe), Err(AutostartError::Read(5)));
        assert!(read_fail.writes.borrow().is_empty());
        assert!(read_fail.deletes.borrow().is_empty());
        assert_eq!(
            view(&read_fail, &exe).state,
            AutostartState::Unreadable(AutostartError::Read(5))
        );

        let write_fail = FakeRun::default();
        *write_fail.write_error.borrow_mut() = Some(AutostartError::Write(13));
        assert_eq!(toggle(&write_fail, &exe), Err(AutostartError::Write(13)));
        assert!(write_fail.values.borrow().is_empty());

        let delete_fail = FakeRun::with(RUN_VALUE_NAME, &expected);
        *delete_fail.delete_error.borrow_mut() = Some(AutostartError::Delete(13));
        assert_eq!(toggle(&delete_fail, &exe), Err(AutostartError::Delete(13)));
        assert_eq!(
            delete_fail
                .values
                .borrow()
                .get(RUN_VALUE_NAME)
                .map(String::as_str),
            Some(expected.as_str())
        );
    }

    #[test]
    fn set_is_idempotent_and_preserves_foreign_values() {
        let fake = FakeRun::default();
        let exe = exe(r"C:\AgentMochi\agentmochi.exe");
        assert_eq!(set(&fake, &exe, false).unwrap(), AutostartState::Disabled);
        assert!(fake.writes.borrow().is_empty());
        assert_eq!(set(&fake, &exe, true).unwrap(), AutostartState::Enabled);
        assert_eq!(fake.writes.borrow().len(), 1);
        assert_eq!(set(&fake, &exe, true).unwrap(), AutostartState::Enabled);
        assert_eq!(fake.writes.borrow().len(), 1);
        assert_eq!(set(&fake, &exe, false).unwrap(), AutostartState::Disabled);
        assert_eq!(fake.deletes.borrow().len(), 1);

        let foreign = FakeRun::with(RUN_VALUE_NAME, r#""C:\Other\other.exe" tray"#);
        assert_eq!(set(&foreign, &exe, false), Err(AutostartError::Conflict));
        assert_eq!(set(&foreign, &exe, true), Err(AutostartError::Conflict));
        assert!(foreign.writes.borrow().is_empty());
        assert!(foreign.deletes.borrow().is_empty());
    }

    #[test]
    fn view_reports_command_errors_without_touching_registry() {
        let fake = FakeRun::default();
        let long = format!(r"C:\{}\agentmochi.exe", "a".repeat(250));
        let view = view(&fake, &exe(&long));
        assert!(matches!(
            view.command,
            Err(AutostartError::CommandTooLong { .. })
        ));
        assert!(matches!(view.state, AutostartState::Unreadable(_)));
        assert!(fake.writes.borrow().is_empty());
        assert!(fake.deletes.borrow().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn decode_reg_sz_requires_even_bytes_strict_utf16_and_single_trailing_nul() {
        let utf16 = |units: &[u16]| -> Vec<u8> {
            units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
        };
        assert_eq!(
            decode_reg_sz(&utf16(&[b'a' as u16, b'b' as u16, 0])),
            Some("ab".into())
        );
        assert_eq!(decode_reg_sz(&utf16(&[0])), Some(String::new()));
        // 奇数尾字节
        assert_eq!(decode_reg_sz(&[b'a', 0, b'b']), None);
        // 缺少末尾 NUL
        assert_eq!(decode_reg_sz(&utf16(&[b'a' as u16])), None);
        // 多个末尾 NUL
        assert_eq!(decode_reg_sz(&utf16(&[b'a' as u16, 0, 0])), None);
        // 嵌入 NUL
        assert_eq!(
            decode_reg_sz(&utf16(&[b'a' as u16, 0, b'b' as u16, 0])),
            None
        );
        // 孤立代理项不是合法 UTF-16
        assert_eq!(decode_reg_sz(&utf16(&[0xD800, 0])), None);
        assert_eq!(decode_reg_sz(&[]), None);
    }

    #[cfg(windows)]
    #[test]
    fn malformed_registry_value_is_foreign_and_never_modified() {
        let fake = FakeRun::with(RUN_VALUE_NAME, INVALID_VALUE_MARKER);
        let exe = exe(r"C:\AgentMochi\agentmochi.exe");
        let view = view(&fake, &exe);
        assert_eq!(view.state, AutostartState::Foreign);
        assert_eq!(toggle(&fake, &exe), Err(AutostartError::Conflict));
        assert_eq!(
            fake.values.borrow().get(RUN_VALUE_NAME).map(String::as_str),
            Some(INVALID_VALUE_MARKER)
        );
        assert!(fake.writes.borrow().is_empty());
        assert!(fake.deletes.borrow().is_empty());
    }
}
