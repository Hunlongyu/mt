//! Keep the Win32 ownership boundary on the clipboard worker. No pointer
//! into global memory or locked clipboard survives a call to this module.
use std::{
    ptr::{self, null, null_mut},
    slice,
};
use windows_sys::{
    Win32::{
        Foundation::{GlobalFree, HGLOBAL, HWND},
        System::{
            Com::CoCreateGuid,
            DataExchange::{
                CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
                GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{
                GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
            },
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE,
            PeekMessageW,
        },
    },
    core::{GUID, w},
};

pub(super) fn sequence() -> u32 {
    // SAFETY: read-only, no clipboard lock or data access.
    unsafe { GetClipboardSequenceNumber() }
}

pub(super) fn session_marker() -> Result<[u8; 16], String> {
    let mut guid = GUID::from_u128(0);
    // SAFETY: CoCreateGuid fills the local GUID synchronously.
    if unsafe { CoCreateGuid(&mut guid) } < 0 {
        return Err("无法创建剪贴板会话标记".into());
    }
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&guid.data1.to_be_bytes());
    bytes[4..6].copy_from_slice(&guid.data2.to_be_bytes());
    bytes[6..8].copy_from_slice(&guid.data3.to_be_bytes());
    bytes[8..].copy_from_slice(&guid.data4);
    Ok(bytes)
}

pub(super) fn register(name: &str) -> Result<u32, String> {
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the terminated name remains live during the call.
    match unsafe { RegisterClipboardFormatW(wide.as_ptr()) } {
        0 => Err("无法注册剪贴板格式".into()),
        id => Ok(id),
    }
}

// EmptyClipboard followed by SetClipboardData requires a non-null HWND.
// A message-only owner never activates or takes focus from the target.
pub(super) struct Owner(HWND);

impl Owner {
    pub(super) fn new() -> Result<Self, String> {
        // SAFETY: use the system STATIC class without a user callback or data.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if hwnd.is_null() {
            return Err("无法创建剪贴板所有者窗口".into());
        }
        Ok(Self(hwnd))
    }

    pub(super) fn pump(&self) {
        let mut msg = MSG::default();
        // SAFETY: run only our own worker window's queue, including synchronous
        // WM_DESTROYCLIPBOARD notifications from other clipboard writers.
        unsafe {
            for _ in 0..16 {
                if PeekMessageW(&mut msg, self.0, 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                DispatchMessageW(&msg);
            }
        }
    }

    pub(super) fn owns_clipboard(&self) -> bool {
        // SAFETY: compare a borrowed HWND without dereferencing it.
        unsafe { GetClipboardOwner() == self.0 }
    }

    pub(super) fn open(&self) -> Option<Opened<'_>> {
        // SAFETY: the owner outlives the guard and cannot cross threads.
        (unsafe { OpenClipboard(self.0) } != 0).then(|| Opened(self))
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: Owner is thread-bound and is the only owner of this HWND.
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

pub(super) struct Opened<'a>(&'a Owner);

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        // SAFETY: constructed only on successful OpenClipboard.
        unsafe {
            CloseClipboard();
        }
    }
}

impl Opened<'_> {
    pub(super) fn ours(&self, id: u32, marker: &[u8; 16]) -> bool {
        self.0.owns_clipboard()
            || (self.available(id)
                && self
                    .read(id, 64)
                    .is_ok_and(|bytes| bytes.starts_with(marker)))
    }

    pub(super) fn available(&self, id: u32) -> bool {
        // SAFETY: read-only format query.
        unsafe { IsClipboardFormatAvailable(id) != 0 }
    }

    pub(super) fn registered(&self) -> impl Iterator<Item = (u32, String)> + '_ {
        let mut id = 0;
        std::iter::from_fn(move || {
            loop {
                // SAFETY: clipboard remains open throughout the enumeration.
                id = unsafe { EnumClipboardFormats(id) };
                if id == 0 {
                    return None;
                }
                if id < 0xc000 {
                    continue;
                }
                let mut name = [0u16; 256];
                // SAFETY: the buffer length is passed in UTF-16 units.
                let count =
                    unsafe { GetClipboardFormatNameW(id, name.as_mut_ptr(), name.len() as i32) };
                if count > 0
                    && let Ok(name) = String::from_utf16(&name[..count as usize])
                {
                    return Some((id, name));
                }
            }
        })
    }

    // Only request HGLOBAL-backed formats. Never pass a GDI handle, a
    // process-private format or a pointer-bearing COM object to GlobalLock.
    pub(super) fn read(&self, id: u32, limit: usize) -> Result<Vec<u8>, String> {
        // SAFETY: the OS owns this handle while the clipboard is open.
        // GlobalSize bounds the copy and the pointer never escapes the lock.
        unsafe {
            let handle = GetClipboardData(id);
            if handle.is_null() {
                return Err("暂时无法读取剪贴板".into());
            }
            let size = GlobalSize(handle);
            if size > limit {
                return Err("剪贴板内容超过限制".into());
            }
            if size == 0 {
                return Err("剪贴板格式不可读".into());
            }
            let bytes = GlobalLock(handle).cast::<u8>();
            if bytes.is_null() {
                return Err("无法锁定剪贴板内容".into());
            }
            let data = slice::from_raw_parts(bytes, size).to_vec();
            GlobalUnlock(handle);
            Ok(data)
        }
    }

    pub(super) fn replace(&self, formats: Vec<Block>) -> Result<(), String> {
        // SAFETY: all allocations were prepared before EmptyClipboard.
        // Only successful SetClipboardData calls transfer ownership.
        unsafe {
            if formats.is_empty() || EmptyClipboard() == 0 {
                return Err("无法写入剪贴板".into());
            }
            for block in formats {
                if SetClipboardData(block.id, block.handle).is_null() {
                    return Err("剪贴板写入不完整，已取消粘贴".into());
                }
                std::mem::forget(block);
            }
        }
        Ok(())
    }
}

pub(super) struct Block {
    pub(super) id: u32,
    handle: HGLOBAL,
}

impl Block {
    pub(super) fn new(id: u32, bytes: &[u8]) -> Result<Self, String> {
        const FAIL: &str = "无法分配剪贴板内存";
        if bytes.is_empty() {
            return Err("剪贴板格式为空".into());
        }
        // SAFETY: both regions cover bytes.len() and are disjoint. Unlock
        // before publishing the handle. Drop frees any untransferred block.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len());
            if handle.is_null() {
                return Err(FAIL.into());
            }
            let block = Self { id, handle };
            let dst = GlobalLock(handle).cast::<u8>();
            if dst.is_null() {
                return Err(FAIL.into());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            GlobalUnlock(handle);
            Ok(block)
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: called only while the block is still owned by us.
        unsafe {
            GlobalFree(self.handle);
        }
    }
}
