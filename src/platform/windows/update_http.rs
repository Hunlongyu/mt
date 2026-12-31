//! Synchronous HTTPS for the update worker. Validate each hop before connecting.
use std::{
    ffi::c_void,
    mem::size_of_val,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use url::{Position, Url};
use windows_sys::{
    Win32::{Foundation::GetLastError, Networking::WinHttp::*},
    core::w,
};

type Result<T> = std::result::Result<T, &'static str>;
const LATEST: &str = "https://github.com/Hunlongyu/mt/releases/latest";
const TAG_PREFIX: &str = "https://github.com/Hunlongyu/mt/releases/tag/";
const BAD_URL: &str = "更新地址不受信任";
const BAD_TAG: &str = "正式版本地址无效";
const TIMEOUT: &str = "更新请求超时";
const TOO_LARGE: &str = "更新文件超过大小限制";
const MAX_REDIRECTS: usize = 4;
const MAX_URL: usize = 8192;

fn endpoint(raw: &str, from: Option<&Url>) -> Result<Url> {
    if raw.is_empty()
        || raw.len() > MAX_URL
        || raw.contains(['\\', '#'])
        || !raw.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(BAD_URL);
    }
    let url = if raw.starts_with('/') && !raw.starts_with("//") {
        from.ok_or(BAD_URL)?.join(raw).map_err(|_| BAD_URL)?
    } else {
        let url = Url::parse(raw).map_err(|_| BAD_URL)?;
        // URL parsing normalizes even empty userinfo and some malformed authorities.
        let (scheme, tail) = raw.split_once("://").ok_or(BAD_URL)?;
        let authority = tail.split(['/', '?']).next().ok_or(BAD_URL)?;
        if !scheme.eq_ignore_ascii_case("https")
            || !authority
                .strip_suffix(":443")
                .unwrap_or(authority)
                .eq_ignore_ascii_case(url.domain().ok_or(BAD_URL)?)
        {
            return Err(BAD_URL);
        }
        url
    };
    let host = url.domain().ok_or(BAD_URL)?;
    let cdn = matches!(
        host,
        "release-assets.githubusercontent.com" | "objects.githubusercontent.com"
    );
    let allowed = match from.and_then(Url::domain) {
        None => matches!(
            host,
            "github.com" | "api.github.com" | "gh-proxy.com" | "ghproxy.net"
        ),
        Some(_) if cdn => true,
        Some("github.com" | "api.github.com") => host == "github.com",
        Some(mirror @ ("gh-proxy.com" | "ghproxy.net")) => host == mirror,
        _ => false,
    };
    if !allowed
        || url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL
    {
        return Err(BAD_URL);
    }
    Ok(url)
}

fn tag(location: &str) -> Result<String> {
    let tag = location.strip_prefix(TAG_PREFIX).ok_or(BAD_TAG)?;
    let mut parts = tag.strip_prefix('v').ok_or(BAD_TAG)?.split('.');
    for _ in 0..3 {
        let part = parts.next().ok_or(BAD_TAG)?;
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return Err(BAD_TAG);
        }
    }
    if parts.next().is_some() {
        return Err(BAD_TAG);
    }
    Ok(tag.to_owned())
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            return Err("无法创建更新连接");
        }
        Ok(Self(raw))
    }

    fn option(&self, key: u32, value: u32) -> Result<()> {
        // SAFETY: these request options take a DWORD by value through a live pointer.
        if unsafe { WinHttpSetOption(self.0, key, (&raw const value).cast(), 4) } == 0 {
            return Err("无法设置更新请求选项");
        }
        Ok(())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this handle uniquely owns a successful, synchronous WinHTTP call.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

// Fields drop in declaration order, children before their parents.
struct Response {
    request: Handle,
    _connection: Handle,
    _session: Handle,
}

fn check(progress: &mut dyn FnMut(usize) -> bool, size: usize, deadline: Instant) -> Result<()> {
    if !progress(size) {
        return Err("已取消更新");
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    Ok(())
}

fn completed(ok: i32, message: &'static str) -> Result<()> {
    if ok != 0 {
        return Ok(());
    }
    // SAFETY: read the failed synchronous call's thread-local error immediately.
    if unsafe { GetLastError() } == ERROR_WINHTTP_TIMEOUT {
        return Err(TIMEOUT);
    }
    Err(message)
}

impl Response {
    fn open(url: &Url, deadline: Instant, progress: &mut dyn FnMut(usize) -> bool) -> Result<Self> {
        check(progress, 0, deadline)?;
        let host: Vec<_> = url
            .domain()
            .ok_or(BAD_URL)?
            .encode_utf16()
            .chain([0])
            .collect();
        // Keep signed asset queries and the mirror's embedded HTTPS path intact.
        let path: Vec<_> = url[Position::BeforePath..]
            .encode_utf16()
            .chain([0])
            .collect();
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .clamp(1, 12000) as i32;
        // SAFETY: strings are NUL terminated, no asynchronous operations or
        // callbacks, and each child is closed before its parent on every path.
        unsafe {
            let session = Handle::new(WinHttpOpen(
                w!("MT"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ))?;
            completed(
                WinHttpSetTimeouts(
                    session.0,
                    remaining.min(3000),
                    remaining.min(5000),
                    remaining.min(5000),
                    remaining.min(8000),
                ),
                "无法设置更新请求超时",
            )?;
            let connection = Handle::new(WinHttpConnect(session.0, host.as_ptr(), 443, 0))?;
            let request = Handle::new(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            request.option(
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_AUTHENTICATION
                    | WINHTTP_DISABLE_COOKIES
                    | WINHTTP_DISABLE_REDIRECTS,
            )?;
            request.option(WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, remaining as u32)?;
            check(progress, 0, deadline)?;
            let sent = completed(
                WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0),
                "无法连接更新服务器",
            );
            check(progress, 0, deadline)?;
            sent?;
            let received = completed(
                WinHttpReceiveResponse(request.0, null_mut()),
                "无法获取更新响应",
            );
            check(progress, 0, deadline)?;
            received?;
            Ok(Self {
                request,
                _connection: connection,
                _session: session,
            })
        }
    }

    fn header(&self, key: u32) -> Result<Option<String>> {
        let mut value = [0u16; MAX_URL + 1];
        let mut bytes = size_of_val(&value) as u32;
        // SAFETY: the buffer is writable for the indicated byte count. On success
        // WinHTTP excludes the terminating UTF-16 NUL from the returned length.
        unsafe {
            if WinHttpQueryHeaders(
                self.request.0,
                key,
                null(),
                value.as_mut_ptr().cast(),
                &mut bytes,
                null_mut(),
            ) == 0
            {
                if GetLastError() == ERROR_WINHTTP_HEADER_NOT_FOUND {
                    return Ok(None);
                }
                return Err("无法读取更新响应头");
            }
        }
        String::from_utf16(&value[..bytes as usize / 2])
            .map(Some)
            .map_err(|_| "更新响应头无效")
    }

    fn location(&self) -> Result<String> {
        self.header(WINHTTP_QUERY_LOCATION)?
            .ok_or("更新重定向缺少目标地址")
    }

    fn body(
        &self,
        limit: usize,
        deadline: Instant,
        progress: &mut dyn FnMut(usize) -> bool,
    ) -> Result<Vec<u8>> {
        let length = self
            .header(WINHTTP_QUERY_CONTENT_LENGTH)?
            .map(|s| s.parse::<usize>().map_err(|_| "更新文件长度无效"))
            .transpose()?;
        if length.is_some_and(|n| n > limit) {
            return Err(TOO_LARGE);
        }
        let mut body = Vec::new();
        let mut block = [0u8; 32768];
        loop {
            // Read at most one extra byte to detect oversized chunked replies.
            let count = block.len().min((limit - body.len()).saturating_add(1));
            let mut n = 0;
            // SAFETY: count is bounded by block.len(), and this call is synchronous.
            let read = completed(
                unsafe {
                    WinHttpReadData(
                        self.request.0,
                        block.as_mut_ptr().cast(),
                        count as u32,
                        &mut n,
                    )
                },
                "无法读取更新文件",
            );
            if n as usize > limit - body.len() {
                return Err(TOO_LARGE);
            }
            if read.is_ok() {
                body.extend_from_slice(&block[..n as usize]);
            }
            check(progress, body.len(), deadline)?;
            read?;
            if n == 0 {
                if length.is_some_and(|size| size != body.len()) {
                    return Err("更新文件下载不完整");
                }
                return Ok(body);
            }
        }
    }
}

pub(crate) fn get(
    address: &str,
    limit: usize,
    progress: &mut dyn FnMut(usize) -> bool,
) -> Result<Vec<u8>> {
    let mut url = endpoint(address, None)?;
    let deadline = Instant::now() + Duration::from_secs(120);
    for _ in 0..=MAX_REDIRECTS {
        let response = Response::open(&url, deadline, progress)?;
        match response.header(WINHTTP_QUERY_STATUS_CODE)?.as_deref() {
            Some("200") => return response.body(limit, deadline, progress),
            Some("301" | "302" | "303" | "307" | "308") => {
                url = endpoint(&response.location()?, Some(&url))?;
            }
            _ => return Err("更新服务器未返回可用文件"),
        }
    }
    Err("更新重定向次数过多")
}

pub(crate) fn latest_tag() -> Result<String> {
    let url = endpoint(LATEST, None)?;
    let deadline = Instant::now() + Duration::from_secs(18);
    let response = Response::open(&url, deadline, &mut |_| true)?;
    if response.header(WINHTTP_QUERY_STATUS_CODE)?.as_deref() != Some("302") {
        return Err("未获取到最新正式版本");
    }
    tag(&response.location()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_addresses_require_an_approved_https_origin() {
        for host in [
            "github.com",
            "api.github.com",
            "gh-proxy.com",
            "ghproxy.net",
        ] {
            assert!(endpoint(&format!("https://{host}:443/a"), None).is_ok());
        }
        for address in [
            "http://github.com/a",
            "https://github.com:8443/a",
            "https://github.com./a",
            "https://github.com.example.org/",
            "https://example.org@github.com/",
            "https://@github.com/",
            "https://:password@github.com/",
            "https://github.com@elsewhere.test/",
            "https://%67ithub.com/a",
            "https://objects.githubusercontent.com/a",
            "https://release-assets.githubusercontent.com/a",
            "https://github.com/a#b",
            "https://github.com/a\r\nX-Test: injected",
            r"https://github.com\elsewhere",
            "https:////github.com",
            "/releases",
        ] {
            assert!(endpoint(address, None).is_err(), "{address:?}");
        }
    }

    #[test]
    fn redirects_keep_official_and_mirror_hosts_separate() {
        let github = endpoint(LATEST, None).unwrap();
        let api = endpoint(
            "https://api.github.com/repos/Hunlongyu/mt/releases/latest",
            None,
        )
        .unwrap();
        let mirror = endpoint(
            "https://ghproxy.net/https://github.com/Hunlongyu/mt/releases/latest",
            None,
        )
        .unwrap();
        assert!(endpoint(LATEST, Some(&api)).is_ok());
        assert!(endpoint("/another", Some(&github)).is_ok());
        assert!(endpoint("/another", Some(&mirror)).is_ok());
        let asset = "https://release-assets.githubusercontent.com/x?sig=a%2Fb%3D&n=1";
        for origin in [&github, &api, &mirror] {
            let cdn = endpoint(asset, Some(origin)).unwrap();
            assert_eq!(cdn.as_str(), asset);
            assert!(endpoint("https://objects.githubusercontent.com/y", Some(&cdn)).is_ok());
            assert!(endpoint(mirror.as_str(), Some(&cdn)).is_err());
            for target in [
                "https://gh-proxy.com/asset",
                "https://api.github.com/test",
                "http://objects.githubusercontent.com/y",
                "https://evil.test/",
                "//evil.test/",
                "https://github.com:8080/a",
                "https://user:secret@github.com/",
            ] {
                assert!(endpoint(target, Some(origin)).is_err(), "{target}");
            }
        }
        assert!(endpoint(LATEST, Some(&mirror)).is_err());
        assert!(endpoint(mirror.as_str(), Some(&github)).is_err());
    }

    #[test]
    fn latest_location_is_a_release_tag_of_this_repository() {
        assert_eq!(tag(&format!("{TAG_PREFIX}v0.1.2")).unwrap(), "v0.1.2");
        for suffix in [
            "",
            "v",
            "0.1.2",
            "v01.2.3",
            "v1.2",
            "v1.2.3.4",
            "v1.2.3-rc.1",
            "v1.2.3?a",
            "v1.2.3#",
            "v1.2.3/other",
            "v1.2.%33",
            "v1.2.3\n",
        ] {
            assert!(tag(&format!("{TAG_PREFIX}{suffix}")).is_err(), "{suffix:?}");
        }
        assert!(tag("https://github.com/other/mt/releases/tag/v0.1.2").is_err());
        assert!(
            tag("https://ghproxy.net/https://github.com/Hunlongyu/mt/releases/tag/v0.1.2").is_err()
        );
    }

    #[test]
    fn cancellation_and_expired_deadline_do_not_require_a_connection() {
        assert_eq!(get(LATEST, 64, &mut |_| false).unwrap_err(), "已取消更新");
        assert_eq!(check(&mut |_| true, 0, Instant::now()), Err(TIMEOUT));
    }

    #[test]
    #[ignore = "contacts GitHub for release metadata and checksums only"]
    fn public_release_metadata() {
        let latest = latest_tag().unwrap();
        assert!(latest.starts_with('v'));
        let sums = get(
            "https://github.com/Hunlongyu/mt/releases/download/v0.1.2/SHA256SUMS.txt",
            64 * 1024,
            &mut |_| true,
        )
        .unwrap();
        let sums = std::str::from_utf8(&sums).unwrap();
        assert!(sums.lines().any(|line| line.ends_with("mt.exe")));
    }

    #[test]
    #[ignore = "仅检查内置镜像返回的公开校验清单"]
    fn public_mirror_checksums() {
        let path = "https://github.com/Hunlongyu/mt/releases/download/v0.1.2/SHA256SUMS.txt";
        let official = get(path, 65536, &mut |_| true).unwrap();
        for base in ["https://gh-proxy.com/", "https://ghproxy.net/"] {
            let mirror = get(&format!("{base}{path}"), 65536, &mut |_| true).unwrap();
            assert_eq!(mirror, official);
        }
    }
}
