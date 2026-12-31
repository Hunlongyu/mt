//! Passive checks run on a worker. An inaccessible target is not evidence
//! that it is missing. Never follow junctions, fetch placeholders or resolve
//! a Shell link interactively.
use super::*;
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
        GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    },
    System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID, AssocQueryStringW},
};

enum Probe {
    Present(u32),
    Missing,
    Unknown,
}

fn probe(path: &Path) -> Probe {
    let mut parts = path.components();
    let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) = (parts.next(), parts.next())
    else {
        return Probe::Unknown;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) {
        return Probe::Unknown;
    }
    let mut current = PathBuf::from(prefix.as_os_str());
    current.push(r"\");
    // SAFETY: all temporary path buffers are terminated and live through
    // their synchronous calls.
    let drive = unsafe { GetDriveTypeW(wide(current.as_os_str()).as_ptr()) };
    if !matches!(drive, DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK) {
        return Probe::Unknown;
    }
    let mut attrs = FILE_ATTRIBUTE_DIRECTORY;
    for part in parts {
        current.push(part);
        let name = wide(current.as_os_str());
        attrs = unsafe { GetFileAttributesW(name.as_ptr()) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            return match unsafe { GetLastError() } {
                ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if drive != DRIVE_REMOVABLE => {
                    Probe::Missing
                }
                _ => Probe::Unknown,
            };
        }
        if attrs
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
            != 0
        {
            return Probe::Unknown;
        }
    }
    Probe::Present(attrs)
}

pub(crate) fn local_attributes(path: &Path) -> Option<u32> {
    match probe(path) {
        Probe::Present(attrs) => Some(attrs),
        _ => None,
    }
}

// Query only the registered protocol name. No part of the address or
// query string is sent to the handler, and no network requests are made.
pub(super) fn protocol_issue(url: &Url) -> Option<String> {
    if matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let scheme = wide(OsStr::new(url.scheme()));
    let mut length = 0;
    // SAFETY: the null output asks for the required size in WCHARs.
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_PROGID,
            scheme.as_ptr(),
            null(),
            std::ptr::null_mut(),
            &mut length,
        )
    };
    // Only HRESULT_FROM_WIN32(ERROR_NO_ASSOCIATION) is definitive.
    (result as u32 == (0x8007_0000 | ERROR_NO_ASSOCIATION))
        .then(|| format!("未注册 {} 协议的处理程序", url.scheme()))
}

fn work_dir_issue(dir: &str) -> Option<String> {
    let path = match options::directory(dir) {
        Ok(path) => path?,
        Err(message) => return Some(message),
    };
    match probe(&path) {
        Probe::Missing => Some("工作目录不存在".into()),
        Probe::Present(attrs) if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 => {
            Some("工作目录必须是文件夹".into())
        }
        _ => None,
    }
}

fn inspect(target: &str, work_dir: &str) -> Result<(), String> {
    if let Some(reason) = work_dir_issue(work_dir) {
        return Err(reason);
    }
    let path = match parse(target)? {
        Target::Url(url) => return protocol_issue(&url).map_or(Ok(()), Err),
        Target::Path(path) => path,
    };
    match probe(&path) {
        Probe::Unknown => return Ok(()),
        Probe::Missing => return Err("目标不存在".into()),
        Probe::Present(attrs) if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 => return Ok(()),
        _ => {}
    }
    if extension_is(&path, "url") {
        internet_shortcut(&path)?;
    } else if extension_is(&path, "lnk") {
        let Ok(_com) = Apartment::enter() else {
            return Ok(());
        };
        let link = options::read_link(&path)?;
        if link
            .target
            .is_some_and(|target| matches!(probe(&target), Probe::Missing))
        {
            return Err("快捷方式目标不存在".into());
        }
        if work_dir.trim().is_empty()
            && let Some(reason) = work_dir_issue(&link.work_dir)
        {
            return Err(format!("快捷方式的{reason}"));
        }
    }
    Ok(())
}

/// None also covers targets whose availability cannot be checked locally.
pub(crate) fn health(target: &str, work_dir: &str) -> Option<String> {
    inspect(target, work_dir).err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_checks_distinguish_absent_and_unverifiable_targets() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_str().unwrap();
        let file = temp.path().join("测试.url");
        let target = file.to_str().unwrap();
        assert_eq!(health(target, ""), Some("目标不存在".into()));
        assert_eq!(health(dir, ""), None);
        assert_eq!(health(dir, target), Some("工作目录不存在".into()));
        fs::write(&file, "[InternetShortcut]\r\nURL=steam://open/main\r\n").unwrap();
        assert!(health(target, "").is_some());
        assert_eq!(health(dir, target), Some("工作目录必须是文件夹".into()));
        fs::write(
            &file,
            "[InternetShortcut]\r\nURL=https://example.invalid\r\n",
        )
        .unwrap();
        assert_eq!(health(target, dir), None);
        assert_eq!(health(r"\\offline.invalid\share\unavailable.lnk", ""), None);
        assert_eq!(health("https://example.invalid", ""), None);
        assert!(health("mt-unregistered-test-67ba1://open", "").is_some());
    }
}
