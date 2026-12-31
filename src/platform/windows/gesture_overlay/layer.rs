//! Each overlay is a small per-pixel-alpha patch. Keeping the caption separate
//! avoids allocating a desktop-sized bitmap between the pointer and the label.
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget,
                ID2D1Factory,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, HBITMAP, HDC,
                SelectObject,
            },
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, ULW_ALPHA,
            UpdateLayeredWindow, WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::{Error, Owned, Result, w},
};
use std::ptr;

struct MemoryDc(HDC);

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: owned memory DC. Deleting it also deselects the bitmap.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

struct Surface {
    // Rust drops these fields in order. Release the bound render target
    // first, then the DC, and only then the bitmap it selected.
    target: ID2D1DCRenderTarget,
    dc: MemoryDc,
    _bitmap: Owned<HBITMAP>,
    capacity: SIZE,
}

impl Surface {
    fn new(size: SIZE) -> Result<Self> {
        // Grow in blocks instead of allocating a new DIB on each mouse move.
        let block = |n: i32| (n + 63) & !63;
        let capacity = SIZE {
            cx: block(size.cx),
            cy: block(size.cy),
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: capacity.cx,
                biHeight: -capacity.cy,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: a top-down 32-bit BGRA bitmap is selected only in our new
        // DC. The resulting COM objects are confined to the creating thread.
        unsafe {
            let bitmap = Owned::new(CreateDIBSection(
                None,
                &info,
                DIB_RGB_COLORS,
                &mut ptr::null_mut(),
                None,
                0,
            )?);
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return Err(Error::from_thread());
            }
            let dc = MemoryDc(hdc);
            if SelectObject(hdc, (*bitmap).into()).is_invalid() {
                return Err(Error::from_thread());
            }
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BindDC(
                hdc,
                &RECT {
                    right: capacity.cx,
                    bottom: capacity.cy,
                    ..Default::default()
                },
            )?;
            Ok(Self {
                target,
                dc,
                _bitmap: bitmap,
                capacity,
            })
        }
    }
}

#[derive(Default)]
pub(super) struct Layer {
    hwnd: HWND,
    origin: POINT,
    size: SIZE,
    surface: Option<Surface>,
}

impl Layer {
    pub(super) fn paint(
        &mut self,
        origin: POINT,
        size: SIZE,
        draw: impl FnOnce(&ID2D1DCRenderTarget) -> Result<()>,
    ) -> Result<()> {
        // A 2500px tail fits in this budget even when drawn diagonally.
        if !(1..=3072).contains(&size.cx)
            || !(1..=3072).contains(&size.cy)
            || size.cx * size.cy > 4_000_000
        {
            return Err(Error::empty());
        }
        if self
            .surface
            .as_ref()
            .is_none_or(|s| size.cx > s.capacity.cx || size.cy > s.capacity.cy)
        {
            self.surface = Some(Surface::new(size)?);
        }
        let target = &self.surface.as_ref().unwrap().target;
        // SAFETY: a complete transparent frame is committed before the first
        // ShowWindow. EndDraw pairs with BeginDraw on drawing failures too.
        unsafe {
            target.BeginDraw();
            target.Clear(None);
            let result = draw(target);
            target.EndDraw(None, None)?;
            result?;
            self.origin = origin;
            self.size = size;
            let first = self.hwnd.is_invalid();
            if first {
                self.hwnd = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_NOACTIVATE
                        | WS_EX_TOOLWINDOW
                        | WS_EX_TOPMOST,
                    w!("STATIC"),
                    None,
                    WS_POPUP | WS_DISABLED,
                    origin.x,
                    origin.y,
                    size.cx,
                    size.cy,
                    None,
                    None,
                    None,
                    None,
                )?;
            }
            self.present(255)?;
            if first {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        Ok(())
    }

    pub(super) fn present(&self, opacity: u8) -> Result<()> {
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: UpdateLayeredWindow copies the requested area synchronously.
        // Use the same premultiplied pixels on every fading frame.
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&self.origin),
                Some(&self.size),
                Some(surface.dc.0),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: this non-activating popup is owned by the GUI thread.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
