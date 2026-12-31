//! Optional per-origin icons. Never send the bookmark path, query, credentials
//! or fragment; never follow redirects to a third-party favicon service.
use super::{
    launcher::{self, Target},
    launcher_icons::decode_bitmap,
};
use std::{
    ffi::c_void,
    io::Cursor,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{Win32::Networking::WinHttp::*, core::w};

const LIMIT: usize = 512 * 1024;

pub(crate) fn origin(target: &str) -> Option<String> {
    let url = match launcher::parse(target).ok()? {
        Target::Url(url) => url,
        Target::Path(path) if path.extension()?.eq_ignore_ascii_case("url") => {
            launcher::local_attributes(&path)?;
            launcher::internet_shortcut(&path).ok()?
        }
        _ => return None,
    };
    let host = url.domain()?.trim_end_matches('.');
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !host.contains('.')
        || [
            ".local",
            ".localhost",
            ".internal",
            ".lan",
            ".invalid",
            ".test",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

struct Handle(*mut c_void);
impl Handle {
    fn new(value: *mut c_void) -> Option<Self> {
        (!value.is_null()).then_some(Self(value))
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: unique non-null synchronous WinHTTP session, connection or request.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

pub(crate) fn fetch(site: &str) -> Option<Vec<u8>> {
    let url = url::Url::parse(site).ok()?;
    if origin(site).as_deref() != Some(site) {
        return None;
    }
    let host: Vec<u16> = url.domain()?.encode_utf16().chain([0]).collect();
    let port = url.port_or_known_default()?;
    let flags = if url.scheme() == "https" {
        WINHTTP_FLAG_SECURE
    } else {
        0
    };
    let deadline = Instant::now() + Duration::from_secs(6);
    // SAFETY: no asynchronous requests. All strings are terminated, reply
    // buffers and their lengths are live for the call. Handles drop in reverse.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("MT"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 1200, 1800, 1200, 1800) == 0 {
            return None;
        }
        let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            w!("/favicon.ico"),
            null(),
            null(),
            null(),
            flags,
        ))?;
        let disable =
            WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disable).cast(),
            4,
        ) == 0
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return None;
        }
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut status).cast(),
            &mut size,
            null_mut(),
        ) == 0
            || status != 200
        {
            return None;
        }
        let mut body = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let mut n = 0;
            if Instant::now() > deadline
                || WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut n,
                ) == 0
                || body.len() + n as usize > LIMIT
            {
                return None;
            }
            if n == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..n as usize]);
        }
        decode_bitmap(Cursor::new(body), 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn site_drops_bookmark_details_and_rejects_non_web_targets() {
        assert_eq!(
            origin("https://example.com/a/?key=private#fragment").as_deref(),
            Some("https://example.com")
        );
        for path in [
            "http://127.0.0.1/",
            "https://[::1]/",
            "http://host.local",
            "https://user:pw@example.com",
            "https://example.com:9000",
            "mailto:user@example.com",
            r"C:\file.exe",
        ] {
            assert_eq!(origin(path), None, "{path}");
        }
    }

    #[test]
    fn decodes_real_icon_and_rejects_html_offline() {
        let ico = include_bytes!("../../../resources/logo.ico");
        let pixels = decode_bitmap(Cursor::new(ico), 1024).unwrap();
        assert_eq!(pixels.len(), super::super::launcher_icons::EDGE.pow(2) * 4);
        assert!(decode_bitmap(Cursor::new(b"<html>"), 1024).is_none());
    }
}
