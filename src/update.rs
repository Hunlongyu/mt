//! MT ships one EXE. The NSH delta reference and output are exactly those
//! bytes, never a tar of the directory containing portable user data.
use crate::platform::windows::update_http;
pub(crate) mod preferences;
use nsh_updater::{Config, Download, Manifest};
use semver::Version;
use serde::Deserialize;
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
};

const REPO: &str = "Hunlongyu/mt";
const ID: &str = "dev.hly.com.mt";
const MAX_EXE: usize = 128 * 1024 * 1024;
const MAX_MANIFEST: usize = 128 * 1024;
const INVALID: &str = "更新信息不完整或来源不符";
const CANCELLED: &str = "已取消更新";
const SOURCES: [(&str, &str); 3] = [
    ("GitHub", ""),
    ("镜像 1", "https://gh-proxy.com/"),
    ("镜像 2", "https://ghproxy.net/"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct File {
    url: String,
    hash: String,
    size: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub version: String,
    exe: File,
    patch: Option<(String, File)>,
}

impl Offer {
    pub fn has_patch(&self) -> bool {
        self.patch.is_some()
    }

    pub fn description(&self) -> String {
        let (kind, size) = match &self.patch {
            Some((_, p)) => ("差分补丁", p.size),
            None => ("完整程序", self.exe.size),
        };
        format!(
            "发现新版本 {} · {kind} {:.1} MB",
            self.version,
            size as f64 / 1048576.0
        )
    }
}

pub(crate) struct Ready {
    pub bytes: Vec<u8>,
    pub hash: String,
    pub source: &'static str,
    pub patched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Progress {
    pub source: &'static str,
    pub percent: usize,
    pub patch: bool,
}

type Result<T> = std::result::Result<T, &'static str>;
type Fetch<'a> = dyn FnMut(&str, usize, &mut dyn FnMut(usize) -> bool) -> Result<Vec<u8>> + 'a;

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn release(tag: &str, current: &str) -> Result<Option<String>> {
    let version = Version::parse(tag.strip_prefix('v').ok_or(INVALID)?).map_err(|_| INVALID)?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err(INVALID);
    }
    let running = Version::parse(current).map_err(|_| INVALID)?;
    Ok(version
        .cmp_precedence(&running)
        .is_gt()
        .then(|| version.to_string()))
}

fn asset_url(version: &str, name: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/v{version}/{name}")
}

fn parse(bytes: &[u8], current: &str, version: &str) -> Result<Offer> {
    if bytes.len() > MAX_MANIFEST {
        return Err(INVALID);
    }
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if manifest.id != ID
        || manifest.version != version
        || release(&format!("v{version}"), current)?.is_none()
    {
        return Err(INVALID);
    }
    let mut config = Config::default();
    config.id = ID.into();
    config.github = Some(REPO.into());
    config.version = current.into();
    config.validate().map_err(|_| INVALID)?;
    let available = config
        .check(bytes, None, &nsh_updater::platform())
        .map_err(|_| INVALID)?
        .ok_or(INVALID)?;
    let exe = File {
        url: available.url,
        size: available
            .size
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(INVALID)?,
        hash: available.sha256.ok_or(INVALID)?.to_ascii_lowercase(),
    };
    if exe.url != asset_url(version, "mt.exe")
        || !valid_hash(&exe.hash)
        || !(1..=MAX_EXE).contains(&exe.size)
    {
        return Err(INVALID);
    }
    let patch = available
        .delta
        .filter(|d| {
            d.url == asset_url(version, "mt.exe.zst")
                && d.from == current
                && d.result.eq_ignore_ascii_case(&exe.hash)
                && valid_hash(&d.base)
                && valid_hash(&d.sha256)
                && (1..exe.size as u64).contains(&d.size)
        })
        .map(|d| {
            (
                d.base.to_ascii_lowercase(),
                File {
                    url: d.url,
                    hash: d.sha256.to_ascii_lowercase(),
                    size: d.size as usize,
                },
            )
        });
    Ok(Offer {
        version: version.into(),
        exe,
        patch,
    })
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    digest: Option<String>,
    size: usize,
    browser_download_url: String,
}

// A proxy cannot vouch for a manifest. If github.com is unreachable, the
// independent GitHub API must supply the digest before a mirror can serve it.
fn from_api(
    bytes: &[u8],
    current: &str,
    fetch: &mut Fetch<'_>,
    live: &dyn Fn() -> bool,
) -> Result<Option<Offer>> {
    let info: Release = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if info.draft || info.prerelease {
        return Err(INVALID);
    }
    let Some(version) = release(&info.tag_name, current)? else {
        return Ok(None);
    };
    let asset = info
        .assets
        .into_iter()
        .find(|a| a.name == nsh_updater::MANIFEST)
        .ok_or(INVALID)?;
    let url = asset_url(&version, nsh_updater::MANIFEST);
    let hash = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .ok_or(INVALID)?;
    if asset.browser_download_url != url
        || !(1..=MAX_MANIFEST).contains(&asset.size)
        || !valid_hash(hash)
    {
        return Err(INVALID);
    }
    let file = File {
        url,
        hash: hash.to_ascii_lowercase(),
        size: asset.size,
    };
    let (bytes, _) = file.get(fetch, &mut |_, _| live())?;
    parse(&bytes, current, &version).map(Some)
}

pub(crate) fn check(live: &dyn Fn() -> bool) -> Result<Option<Offer>> {
    let current = env!("CARGO_PKG_VERSION");
    // The last release before NSH has no manifest. An older tag is sufficient
    // to report no update there, without using an API quota or a mirror.
    if let Ok(tag) = update_http::latest_tag() {
        let Some(version) = release(&tag, current)? else {
            return Ok(None);
        };
        if !live() {
            return Err(CANCELLED);
        }
        let url = asset_url(&version, nsh_updater::MANIFEST);
        if let Ok(bytes) = update_http::get(&url, MAX_MANIFEST, &mut |_| live()) {
            return parse(&bytes, current, &version).map(Some);
        }
    }
    if !live() {
        return Err(CANCELLED);
    }
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let bytes = update_http::get(&api, 1024 * 1024, &mut |_| live())
        .map_err(|_| "无法获取官方更新信息，请稍后重试")?;
    from_api(&bytes, current, &mut update_http::get, live)
}

impl File {
    fn verify(&self, bytes: &[u8]) -> bool {
        let mut download = Download::new(&self.hash, Some(self.size as u64));
        bytes.len() == self.size && download.update(bytes).is_ok() && download.finish().is_ok()
    }

    fn get(
        &self,
        fetch: &mut Fetch<'_>,
        progress: &mut dyn FnMut(&'static str, usize) -> bool,
    ) -> Result<(Vec<u8>, &'static str)> {
        for (source, prefix) in SOURCES {
            if !progress(source, 0) {
                return Err(CANCELLED);
            }
            let url = format!("{prefix}{}", self.url);
            if let Ok(bytes) = fetch(&url, self.size, &mut |n| {
                progress(source, n * 100 / self.size)
            }) && self.verify(&bytes)
            {
                return Ok((bytes, source));
            }
        }
        Err("所有下载源均未返回通过校验的文件")
    }
}

fn read_base(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_EXE as u64 {
        return None;
    }
    let mut base = Vec::new();
    file.take(MAX_EXE as u64 + 1).read_to_end(&mut base).ok()?;
    (base.len() <= MAX_EXE).then_some(base)
}

pub(crate) fn download(offer: Offer, progress: &mut dyn FnMut(Progress) -> bool) -> Result<Ready> {
    let path = std::env::current_exe().map_err(|_| "无法定位当前程序")?;
    obtain(offer, &path, &mut update_http::get, progress)
}

fn obtain(
    offer: Offer,
    path: &Path,
    fetch: &mut Fetch<'_>,
    progress: &mut dyn FnMut(Progress) -> bool,
) -> Result<Ready> {
    let report = |patch, source, percent| Progress {
        source,
        percent,
        patch,
    };
    if let Some((hash, patch)) = &offer.patch
        && let Some(base) = read_base(path)
        && nsh_updater::sha256(&base) == *hash
        && let Ok((delta, source)) = patch.get(fetch, &mut |s, n| progress(report(true, s, n)))
    {
        // Never let a patch expand past the declared EXE size.
        let mut bytes = vec![0; offer.exe.size];
        let mut out = Cursor::new(bytes.as_mut_slice());
        if nsh_updater::delta::apply(&base, &delta[..], &mut out, &offer.exe.hash).is_ok()
            && out.position() == offer.exe.size as u64
            && offer.exe.verify(&bytes)
        {
            return Ok(Ready {
                bytes,
                hash: offer.exe.hash,
                source,
                patched: true,
            });
        }
    }
    let (bytes, source) = offer
        .exe
        .get(fetch, &mut |s, n| progress(report(false, s, n)))?;
    Ok(Ready {
        bytes,
        hash: offer.exe.hash,
        source,
        patched: false,
    })
}

#[cfg(test)]
mod tests;
