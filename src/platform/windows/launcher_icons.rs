//! Read local icon resources on a single COM worker. No Shell execution,
//! shortcut resolution dialogs, URL requests or access to remote volumes.
use super::launcher::{self, OpenMode, Target, local_attributes};
use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};
use tokio::sync::oneshot;
use windows::Win32::{
    Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, GdiFlush, HDC, SelectObject,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
    UI::{
        Shell::{
            ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW, IShellLinkW,
            SHDefExtractIconW, SHFILEINFOW, SHGFI_ICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW,
            SLGP_RAWPATH, ShellLink,
        },
        WindowsAndMessaging::{DI_NORMAL, DrawIconEx, HICON},
    },
};
use windows_core::{HSTRING, Interface, Owned, PCWSTR, PWSTR};
pub(crate) const EDGE: usize = 64;
pub(crate) struct Lookup {
    pub pixels: Option<Vec<u8>>,
    pub issue: Option<String>,
    pub site: Option<String>,
}
enum Request {
    Icon(String, String, String, oneshot::Sender<Lookup>),
    Health(Vec<(String, String)>, oneshot::Sender<Vec<Option<String>>>),
    Running(Vec<String>, oneshot::Sender<Vec<Option<OpenMode>>>),
}

pub(crate) struct Loader {
    requests: Option<Sender<Request>>,
    worker: Option<JoinHandle<()>>,
}

impl Loader {
    pub(crate) fn new() -> Option<Self> {
        let (requests, inbox) = mpsc::channel::<Request>();
        let worker = thread::Builder::new()
            .name("mt-launcher-icons".into())
            .spawn(move || {
                let Ok(_com) = launcher::Apartment::enter() else {
                    return;
                };
                for request in inbox {
                    match request {
                        Request::Icon(path, custom, dir, reply) if !reply.is_closed() => {
                            let issue = launcher::health(&path, &dir);
                            let site = custom
                                .is_empty()
                                .then(|| super::favicon::origin(&path))
                                .flatten();
                            let pixels = custom_icon(&custom)
                                .or_else(|| icon(&path).and_then(|icon| pixels(*icon)));
                            let _ = reply.send(Lookup {
                                pixels,
                                issue,
                                site,
                            });
                        }
                        Request::Running(paths, reply) if !reply.is_closed() => {
                            let _ = reply.send(launcher::running_targets(&paths));
                        }
                        Request::Health(targets, reply) if !reply.is_closed() => {
                            let issues = targets
                                .into_iter()
                                .take_while(|_| !reply.is_closed())
                                .map(|(path, dir)| launcher::health(&path, &dir))
                                .collect();
                            let _ = reply.send(issues);
                        }
                        _ => {}
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests: Some(requests),
            worker: Some(worker),
        })
    }

    pub(crate) fn request(
        &self,
        path: String,
        custom: String,
        dir: String,
    ) -> oneshot::Receiver<Lookup> {
        let (send, recv) = oneshot::channel();
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Icon(path, custom, dir, send));
        }
        recv
    }

    pub(crate) fn running(&self, paths: Vec<String>) -> oneshot::Receiver<Vec<Option<OpenMode>>> {
        let (tx, rx) = oneshot::channel();
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Running(paths, tx));
        }
        rx
    }

    pub(crate) fn health(
        &self,
        targets: Vec<(String, String)>,
    ) -> oneshot::Receiver<Vec<Option<String>>> {
        let (tx, rx) = oneshot::channel();
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Health(targets, tx));
        }
        rx
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn icon(text: &str) -> Option<Owned<HICON>> {
    match launcher::parse(text).ok()? {
        Target::Url(url) => browser(url.scheme()),
        Target::Path(path) => file(&path, true),
    }
}

// Read image contents only for an explicitly chosen override. Ordinary
// documents keep their association icon, even when they happen to be images.
fn custom_icon(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() {
        return None;
    }
    let Target::Path(path) = launcher::parse(text).ok()? else {
        return None;
    };
    if local_attributes(&path)? & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return None;
    }
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "ico" | "exe" | "dll" => pixels(*resource(&path, 0)?),
        "lnk" => pixels(*shortcut(&path)?),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" => {
            let file = std::fs::File::open(path).ok()?;
            if file.metadata().ok()?.len() > 16 * 1024 * 1024 {
                return None;
            }
            decode_bitmap(std::io::BufReader::new(file), 4096)
        }
        _ => None,
    }
}

pub(super) fn decode_bitmap(
    input: impl std::io::BufRead + std::io::Seek,
    max_side: u32,
) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(input).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(if max_side <= 1024 { 16 } else { 96 } * 1024 * 1024);
    reader.limits(limits);
    let edge = EDGE as u32;
    let image = reader.decode().ok()?.thumbnail(edge, edge).into_rgba8();
    let mut canvas = image::RgbaImage::new(edge, edge);
    let x = (edge - image.width()) / 2;
    let y = (edge - image.height()) / 2;
    image::imageops::replace(&mut canvas, &image, x.into(), y.into());
    Some(canvas.into_raw())
}

fn browser(scheme: &str) -> Option<Owned<HICON>> {
    let mut path = vec![0; 32768];
    let mut len = path.len() as u32;
    // SAFETY: the association key is just the protocol; the writable buffer
    // holds len UTF-16 code units, including the terminator on success.
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            &HSTRING::from(scheme),
            PCWSTR::null(),
            Some(PWSTR(path.as_mut_ptr())),
            &mut len,
        )
    }
    .ok()
    .ok()?;
    let path = PathBuf::from(terminated(&path)?);
    local_attributes(&path)?;
    resource(&path, 0)
}

fn terminated(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&c| c == 0)?;
    String::from_utf16(&buf[..end])
        .ok()
        .filter(|s| !s.is_empty())
}

fn file(path: &Path, allow_link: bool) -> Option<Owned<HICON>> {
    let folder = local_attributes(path)? & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let ext = |s: &str| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(s));
    if !folder {
        if ext("lnk") {
            return allow_link.then(|| shortcut(path)).flatten();
        }
        if ext("url") {
            return browser(launcher::internet_shortcut(path).ok()?.scheme());
        }
        if (ext("exe") || ext("ico"))
            && let Some(icon) = resource(path, 0)
        {
            return Some(icon);
        }
    }
    // Request the system's folder or associated file-type icon without
    // invoking thumbnail providers or following content-specific references.
    let attrs = if folder {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut info = SHFILEINFOW::default();
    // SAFETY: SHGFI_ICON transfers one owned icon to the caller.
    unsafe {
        SHGetFileInfoW(
            &HSTRING::from(path.as_os_str()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_USEFILEATTRIBUTES,
        );
        (!info.hIcon.is_invalid()).then(|| Owned::new(info.hIcon))
    }
}

fn shortcut(path: &Path) -> Option<Owned<HICON>> {
    // SAFETY: run inside the worker apartment. Read stored paths only;
    // never call Resolve, which can search the network or display UI.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = vec![0; 32768];
        let mut index = 0;
        if link.GetIconLocation(&mut buf, &mut index).is_ok()
            && let Some(text) = terminated(&buf)
            && let Ok(Target::Path(location)) = launcher::parse(&text)
            && local_attributes(&location).is_some()
            && let Some(icon) = resource(&location, index)
        {
            return Some(icon);
        }
        buf.fill(0);
        link.GetPath(&mut buf, null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        let Target::Path(target) = launcher::parse(&terminated(&buf)?).ok()? else {
            return None;
        };
        file(&target, false)
    }
}

fn resource(path: &Path, index: i32) -> Option<Owned<HICON>> {
    let mut icon = HICON::default();
    // SAFETY: request a single owned icon from a checked local file.
    unsafe {
        SHDefExtractIconW(
            &HSTRING::from(path.as_os_str()),
            index,
            0,
            Some(&mut icon),
            None,
            EDGE as u32,
        )
        .ok()
        .ok()?;
        (!icon.is_invalid()).then(|| Owned::new(icon))
    }
}

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: this is the DC returned by CreateCompatibleDC on this thread.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

fn pixels(icon: HICON) -> Option<Vec<u8>> {
    // Two backgrounds recover alpha for both modern ARGB and old masked icons.
    const AREA: usize = EDGE * EDGE;
    const SIDE: i32 = EDGE as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIDE,
            biHeight: -2 * SIDE,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: the top-down 32-bit DIB has two tightly packed square regions.
    // Flush GDI before reading and dispose the DC before its selected bitmap.
    unsafe {
        let mut bits = null_mut();
        let bitmap =
            Owned::new(CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?);
        let dc = MemoryDc(CreateCompatibleDC(None));
        if bits.is_null() || dc.0.is_invalid() || SelectObject(dc.0, (*bitmap).into()).is_invalid()
        {
            return None;
        }
        let bits = bits.cast::<u8>();
        bits.write_bytes(0, AREA * 4);
        bits.add(AREA * 4).write_bytes(255, AREA * 4);
        for y in [0, SIDE] {
            DrawIconEx(dc.0, 0, y, icon, SIDE, SIDE, 0, None, DI_NORMAL).ok()?;
        }
        GdiFlush().ok().ok()?;
        let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), 2 * AREA);
        let (black, white) = pixels.split_at(AREA);
        let mut rgba = Vec::with_capacity(AREA * 4);
        for (&[b, g, r, _], w) in black.iter().zip(white) {
            let a = 255 - w[1].saturating_sub(g);
            let straight = |v| ((u16::from(v) * 255) / u16::from(a.max(1))).min(255) as u8;
            rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
        }
        Some(rgba)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_reports_paths_and_working_directories_in_order_without_requesting_icons() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("文字.txt");
        std::fs::write(&target, b"test").unwrap();
        let target = target.to_str().unwrap().to_owned();
        let missing = root.path().join("缺失").to_str().unwrap().to_owned();
        let loader = Loader::new().unwrap();
        let result = loader
            .health(vec![
                (missing.clone(), String::new()),
                (target.clone(), String::new()),
                (target, missing),
            ])
            .blocking_recv()
            .unwrap();
        assert_eq!(result[0].as_deref(), Some("目标不存在"));
        assert_eq!(result[1], None);
        assert!(
            result[2]
                .as_ref()
                .is_some_and(|message| message.contains("工作目录"))
        );
    }

    #[test]
    fn local_icons_and_explicit_shortcut_art_preserve_alpha() {
        let tmp = tempfile::tempdir().unwrap();
        let art = tmp.path().join("本地图标.ico");
        let target = tmp.path().join("文档.txt");
        let shortcut = tmp.path().join("文档链接.lnk");
        std::fs::write(&art, include_bytes!("../../../resources/logo.ico")).unwrap();
        std::fs::write(&target, b"MT").unwrap();
        let _com = launcher::Apartment::enter().unwrap();
        // SAFETY: create a test-only link to a temporary text file. Neither
        // the link nor its target is launched.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
            link.SetIconLocation(&HSTRING::from(art.as_os_str()), 0)
                .unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(shortcut.as_os_str()), true)
                .unwrap();
        }
        let loader = Loader::new().unwrap();
        let load = |path: &Path| {
            loader
                .request(path.to_str().unwrap().into(), String::new(), String::new())
                .blocking_recv()
                .unwrap()
                .pixels
        };
        let bitmap = load(&art).unwrap();
        assert_eq!(bitmap.len(), EDGE * EDGE * 4);
        let pixels = bitmap.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| p[3] == 0));
        assert!(pixels.iter().any(|p| p[3] == 255));
        assert!(load(&shortcut).is_some_and(|p| p == bitmap));
        assert!(load(&target).is_some());
        assert!(load(tmp.path()).is_some());
        assert!(load(&tmp.path().join("missing.exe")).is_none());
        let custom = |source: &Path| {
            loader
                .request(
                    target.to_str().unwrap().into(),
                    source.to_str().unwrap().into(),
                    String::new(),
                )
                .blocking_recv()
                .unwrap()
                .pixels
                .unwrap()
        };
        assert_eq!(custom(&art), bitmap);
        assert_eq!(
            custom(&tmp.path().join("missing.png")),
            load(&target).unwrap()
        );
        let png = tmp.path().join("自选.png");
        image::RgbaImage::from_pixel(128, 64, image::Rgba([255, 10, 30, 255]))
            .save(&png)
            .unwrap();
        let override_pixels = custom(&png);
        let samples = override_pixels.as_chunks::<4>().0;
        assert_eq!(samples[EDGE / 2], [0, 0, 0, 0]);
        assert_eq!(samples[EDGE * EDGE / 2 + EDGE / 2], [255, 10, 30, 255]);
    }
}
