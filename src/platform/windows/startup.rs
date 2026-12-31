//! Manage only this installation's opt-in current-user login entry.
use std::{
    env,
    path::{Path, absolute},
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::Registry::*,
    },
    core::w,
};

const RUN: *const u16 = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: *const u16 = w!("MT");
const READ: &str = "无法读取当前用户的开机启动设置";
const WRITE: &str = "无法更改开机启动，请检查系统权限后重试";
const CONFLICT: &str = "已有其他 MT 启动命令，已保留原设置";
const INVALID: &str = "当前路径不支持登记开机启动";
const MAX: usize = 260;

type Result<T> = std::result::Result<T, &'static str>;

fn command(exe: &Path, data: Option<&Path>) -> Result<Vec<u16>> {
    fn quoted(path: &Path) -> Result<String> {
        let value = path.to_str().ok_or(INVALID)?;
        if !path.is_absolute() || value.contains(['"', '\0', '\n', '\r']) {
            return Err(INVALID);
        }
        // Escape terminal backslashes before the closing command-line quote.
        let tail = value.len() - value.trim_end_matches('\\').len();
        Ok(format!("\"{value}{}\"", "\\".repeat(tail)))
    }
    let mut text = quoted(exe)?;
    if let Some(dir) = data {
        text.push_str(" --data-dir ");
        text.push_str(&quoted(dir)?);
    }
    let value: Vec<_> = text.encode_utf16().chain([0]).collect();
    if value.len() > MAX {
        return Err(INVALID);
    }
    Ok(value)
}

fn current() -> Result<Vec<u16>> {
    let exe = env::current_exe().map_err(|_| INVALID)?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    let resumed = args.first().is_some_and(|v| v == "--mt-update-resume");
    let mut dir = crate::data::explicit_dir(args)
        .map_err(|_| INVALID)?
        .map(absolute)
        .transpose()
        .map_err(|_| INVALID)?;
    // The update helper always forwards the resolved directory. Avoid
    // turning a normal portable launch into a fixed data path on restart.
    if resumed
        && let Ok(default) =
            crate::data::default_dir(exe.parent().ok_or(INVALID)?, env::var_os("LOCALAPPDATA"))
        && dir.as_ref() == Some(&default)
    {
        dir = None;
    }
    command(&exe, dir.as_deref())
}

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: unique owned key returned by open/create.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn open(write: bool, create: bool) -> Result<Option<Self>> {
        let mut key = null_mut();
        let access = KEY_QUERY_VALUE | if write { KEY_SET_VALUE } else { 0 };
        // SAFETY: only a static NUL-terminated subkey, with a valid output handle.
        let result = unsafe {
            if create {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    RUN,
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    access,
                    null(),
                    &mut key,
                    null_mut(),
                )
            } else {
                RegOpenKeyExW(HKEY_CURRENT_USER, RUN, 0, access, &mut key)
            }
        };
        match result {
            ERROR_SUCCESS => Ok(Some(Key(key))),
            ERROR_FILE_NOT_FOUND if !create => Ok(None),
            _ if write => Err(WRITE),
            _ => Err(READ),
        }
    }

    fn read(&self, expected: &[u16]) -> Result<bool> {
        let mut buf = [0u16; MAX];
        let mut size = size_of_val(&buf) as u32;
        let mut kind = 0;
        // SAFETY: size is in bytes and the complete buffer is writable.
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                NAME,
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match result {
            ERROR_FILE_NOT_FOUND => Ok(false),
            ERROR_SUCCESS
                if kind == REG_SZ
                    && size as usize == size_of_val(expected)
                    && buf.get(..expected.len()) == Some(expected) =>
            {
                Ok(true)
            }
            ERROR_SUCCESS | ERROR_MORE_DATA => Err(CONFLICT),
            _ => Err(READ),
        }
    }

    fn set(&self, value: &[u16], enabled: bool) -> Result<()> {
        // SAFETY: the value includes the final NUL, size supplied in bytes.
        let code = unsafe {
            if enabled {
                RegSetValueExW(
                    self.0,
                    NAME,
                    0,
                    REG_SZ,
                    value.as_ptr().cast(),
                    size_of_val(value) as u32,
                )
            } else {
                RegDeleteValueW(self.0, NAME)
            }
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(WRITE)
        }
    }
}

pub(crate) fn registered() -> Result<bool> {
    let expected = current()?;
    match Key::open(false, false)? {
        None => Ok(false),
        Some(key) => key.read(&expected),
    }
}

fn change(
    enabled: bool,
    read: impl Fn() -> Result<bool>,
    write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if read()? != enabled {
        write()?;
        if read()? != enabled {
            return Err("开机启动状态未生效，请重新打开设置检查");
        }
    }
    Ok(())
}

/// Called only by Apply / Save after an explicit switch change.
pub(crate) fn save(enabled: bool) -> Result<()> {
    let expected = current()?;
    let Some(key) = Key::open(true, enabled)? else {
        return Ok(());
    };
    change(
        enabled,
        || key.read(&expected),
        || key.set(&expected, enabled),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_command_keeps_only_the_exe_and_explicit_data_directory() {
        let exe = Path::new(r"C:\Program Files\MT\mt.exe");
        let decode = |d| {
            let value = command(exe, d).unwrap();
            assert_eq!(value.last(), Some(&0));
            String::from_utf16(&value[..value.len() - 1]).unwrap()
        };
        assert_eq!(decode(None), r#""C:\Program Files\MT\mt.exe""#);
        assert_eq!(
            decode(Some(Path::new(r"D:\中文 资料\"))),
            r#""C:\Program Files\MT\mt.exe" --data-dir "D:\中文 资料\\""#
        );
        assert!(command(exe, Some(Path::new("relative"))).is_err());
        assert!(command(exe, Some(Path::new(r#"D:\bad"path"#))).is_err());
        assert!(command(exe, Some(Path::new(&format!("D:\\{}", "a".repeat(MAX))))).is_err());
    }

    #[test]
    fn only_change_an_owned_value_then_verify_it() {
        use std::cell::Cell;
        let foreign = || Err(CONFLICT);
        assert_eq!(change(false, foreign, || panic!()), Err(CONFLICT));
        assert_eq!(change(true, foreign, || panic!()), Err(CONFLICT));
        assert!(change(false, || Ok(false), || panic!()).is_ok());
        assert!(change(true, || Ok(false), || Ok(())).is_err());
        assert_eq!(change(true, || Ok(false), || Err(WRITE)), Err(WRITE));
        let current = Cell::new(false);
        for enabled in [true, false] {
            change(
                enabled,
                || Ok(current.get()),
                || {
                    current.set(enabled);
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(current.get(), enabled);
        }
    }
}
