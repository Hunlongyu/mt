//! Classify without probing the filesystem on hover. Only user-initiated
//! opens resolve a path, and paths are selected in Explorer, never executed.
use std::{
    path::{Component, Path, Prefix},
    ptr::null,
};
use url::Url;
use windows_sys::{
    Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{
            Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems, ShellExecuteW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::w,
};

enum Target {
    Link(Url),
    Email(String),
    File(String),
}

fn path(value: &str) -> Option<Target> {
    if value.is_empty() || value.len() > 131_072 || value.chars().any(char::is_control) {
        return None;
    }
    let path = Path::new(value);
    if let Some(Component::Prefix(prefix)) = path.components().next()
        && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        && path.is_absolute()
        && !value[prefix.as_os_str().len()..].contains([':', '"', '*', '?'])
    {
        return Some(Target::File(value.replace('/', "\\")));
    }
    None
}

fn classify(text: &str, files: &[String]) -> Option<Target> {
    if let Some(first) = files.first() {
        return path(first);
    }
    let s = text.trim();
    if s.is_empty() || s.len() > 131_072 || s.chars().any(char::is_control) {
        return None;
    }
    if let Some(file) = path(s.trim_matches('"')) {
        return Some(file);
    }
    if s.contains(['"', '\\']) || s.chars().any(char::is_whitespace) {
        return None;
    }
    let url = if s
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www."))
    {
        Url::parse(&format!("https://{s}"))
    } else if s.contains("://") {
        Url::parse(s)
    } else {
        let (account, domain) = s.split_once('@')?;
        if account.is_empty()
            || !account
                .chars()
                .all(|c| c.is_alphanumeric() || ".-_+".contains(c))
            || !domain.contains('.')
            || domain.split('.').any(|part| {
                part.is_empty() || !part.chars().all(|c| c.is_alphanumeric() || c == '-')
            })
        {
            return None;
        }
        return Some(Target::Email(format!("mailto:{s}")));
    }
    .ok()?;
    (matches!(url.scheme(), "http" | "https" | "ftp") && url.has_host())
        .then_some(Target::Link(url))
}

pub fn open_action(text: &str, files: &[String]) -> Option<&'static str> {
    Some(match classify(text, files)? {
        Target::Link(_) => "打开链接",
        Target::Email(_) => "打开邮箱",
        Target::File(_) => "定位文件",
    })
}

pub fn open_target(text: &str, files: &[String]) -> Result<(), String> {
    let target = classify(text, files).ok_or("无法打开该内容")?;
    let (value, file) = match target {
        Target::Link(url) => (url.to_string(), false),
        Target::Email(url) => (url, false),
        Target::File(path) => (path, true),
    };
    let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
    // SAFETY: The worker calls this synchronously. The strings live through
    // the call and each allocated PIDL is released by its matching allocator.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("无法初始化资源管理器".into());
        }
        let result = if file {
            let item = ILCreateFromPathW(value.as_ptr());
            if item.is_null() {
                false
            } else {
                let ok = SHOpenFolderAndSelectItems(item, 0, null(), 0) >= 0;
                ILFree(item);
                ok
            }
        } else {
            ShellExecuteW(
                std::ptr::null_mut(),
                w!("open"),
                value.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            ) as isize
                > 32
        };
        CoUninitialize();
        if result {
            Ok(())
        } else if file {
            Err("文件已不存在或无法定位".into())
        } else {
            Err("无法打开链接或邮箱".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_emails_and_absolute_file_paths_are_openable() {
        assert_eq!(open_action("www.example.org/path", &[]), Some("打开链接"));
        assert_eq!(open_action("https://example.org", &[]), Some("打开链接"));
        assert_eq!(
            open_action("person+news@example.org", &[]),
            Some("打开邮箱")
        );
        assert_eq!(
            open_action(r#""D:\图片\绘画 01.png""#, &[]),
            Some("定位文件")
        );
        assert_eq!(open_action("", &[r"D:\app.exe".into()]), Some("定位文件"));
        for invalid in [
            "data:text/html,hello",
            "javascript:alert(1)",
            "file:///D:/app.exe",
            "mailto:a@b.com?x=y",
            "a\nb@c.com",
            r"\\.\PhysicalDrive0",
            "cmd",
            r"D:\x:stream",
        ] {
            assert_eq!(open_action(invalid, &[]), None, "{invalid}");
        }
        assert_eq!(
            open_action("https://example.org", &["https://example.org".into()]),
            None
        );
    }
}
