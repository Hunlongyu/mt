//! Windows clipboard adapter. All operations, including conversion and
//! retry delays, belong to the single clipboard worker, never the UI thread.
mod admin;
mod bitmap;
mod formats;
mod native;
mod open;
pub(crate) mod protection;

pub(crate) use admin::helper_main;
pub use open::{open_action, open_target};

use super::Foreground;
use crate::clips::{Capture, Payload};
use native::{Block, Opened, Owner, register, sequence};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT},
    UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    },
};

const TEXT: u32 = CF_UNICODETEXT as u32;
const FILES: u32 = CF_HDROP as u32;
const DIB: u32 = CF_DIB as u32;
const DIB_V5: u32 = CF_DIBV5 as u32;
const LOST_FOCUS: &str = "原窗口已切换，已取消粘贴";

pub struct Clipboard {
    owner: Owner,
    watch: Watch,
    formats: Formats,
    admin_paste: bool,
    shutdown: Arc<AtomicBool>,
}

struct Watch {
    last: u32,
    attempts: u8,
}

impl Watch {
    fn ignore(sequence: u32) -> Self {
        Self {
            last: sequence,
            attempts: 0,
        }
    }

    fn pending(&mut self, observed: u32, recording: bool) -> bool {
        if !recording {
            *self = Self::ignore(observed);
        } else if observed != self.last {
            self.last = observed;
            self.attempts = 4;
        }
        self.attempts > 0
    }

    fn finish(
        &mut self,
        current: u32,
        snapshot: Result<Snapshot, String>,
    ) -> Result<Option<Capture>, String> {
        if current != self.last {
            // A delayed renderer or a subsequent copy changed the sequence.
            // Start fresh on the next tick, never mix successive captures.
            return Ok(None);
        }
        // Only the unlocked snapshot participates in expensive decoding.
        // A subsequent copy during image encoding is read on the next tick.
        let result = snapshot.and_then(Snapshot::decode);
        if result.is_err() {
            self.attempts -= 1;
            if self.attempts > 0 {
                return Ok(None);
            }
        }
        self.attempts = 0;
        result
    }
}

#[derive(Default)]
struct Snapshot {
    payload: Payload,
    text: Vec<u8>,
    files: Vec<u8>,
    image: Option<(Vec<u8>, bool)>,
}

impl Snapshot {
    fn decode(self) -> Result<Option<Capture>, String> {
        let mut payload = self.payload;
        payload.text = formats::unicode(&self.text)?;
        let html_len = formats::html_bytes(&payload.html)?.len();
        payload.html.truncate(html_len);
        if !self.files.is_empty() {
            payload.files = formats::file_paths(&self.files)?;
        }
        let mut pixels = None;
        if let Some((bytes, is_dib)) = self.image {
            let (png, image) = bitmap::to_png(bytes, is_dib)?;
            payload.image = png;
            pixels = Some(image);
        } else if payload.text.is_empty() && !payload.html.is_empty() && payload.files.is_empty() {
            payload.text = formats::plain_html(&payload.html)?;
        }
        if payload.files.is_empty()
            && payload.text.is_empty()
            && payload.html.is_empty()
            && payload.image.is_empty()
            && payload.formats.is_empty()
        {
            return Ok(None);
        }
        Ok(Some(Capture { payload, pixels }))
    }
}

struct Formats {
    html: u32,
    png: u32,
    png_mime: u32,
    sensitive: u32,
    history: u32,
    writeback: u32,
    marker: [u8; 16],
}

impl Clipboard {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            owner: Owner::new()?,
            admin_paste: false,
            shutdown: Arc::default(),
            // Ignore whatever was already on the clipboard before startup.
            watch: Watch::ignore(sequence()),
            formats: Formats {
                html: register("HTML Format")?,
                png: register("PNG")?,
                png_mime: register("image/png")?,
                sensitive: register("ExcludeClipboardContentFromMonitorProcessing")?,
                history: register("CanIncludeInClipboardHistory")?,
                writeback: register("application/x-mt-writeback")?,
                marker: native::session_marker()?,
            },
        })
    }

    pub fn set_admin_paste(&mut self, enabled: bool) {
        self.admin_paste = enabled;
    }

    pub fn set_shutdown(&mut self, shutdown: Arc<AtomicBool>) {
        self.shutdown = shutdown;
    }

    /// A failed open or delayed render is retried on subsequent ticks.
    /// Never keep retrying a bad payload, or import data copied while paused.
    pub fn poll(&mut self, recording: bool) -> Result<Option<Capture>, String> {
        self.owner.pump();
        if !self.watch.pending(sequence(), recording) {
            return Ok(None);
        }
        let result = self.formats.capture(&self.owner, self.watch.attempts);
        self.watch.finish(sequence(), result)
    }
}

fn permits_history(excluded: bool, setting: Option<&[u8]>) -> bool {
    !excluded && setting.is_none_or(|bytes| bytes.starts_with(&1u32.to_le_bytes()))
}

impl Formats {
    fn capture(&self, owner: &Owner, attempts: u8) -> Result<Snapshot, String> {
        let open = owner.open().ok_or("系统剪贴板正忙")?;
        // Honor the producer's opt-out before requesting any contents,
        // including delayed-rendered formats. A present but unreadable
        // history flag also opts out. Imported sensitive items are handled
        // separately and retain these markers on writeback.
        let history = open
            .available(self.history)
            .then(|| open.read(self.history, 64).unwrap_or_default());
        if !permits_history(open.available(self.sensitive), history.as_deref())
            || open.ours(self.writeback, &self.marker)
        {
            return Ok(Snapshot::default());
        }
        let mut raw = Snapshot::default();
        if open.available(TEXT) {
            raw.text = open.read(TEXT, formats::MAX_TEXT * 2 + 32)?;
        }
        if open.available(self.html) {
            raw.payload.html = open.read(self.html, formats::MAX_HTML + 32)?;
        }
        if open.available(FILES) {
            raw.files = open.read(FILES, formats::MAX_DROP)?;
        }
        let mut remaining = formats::MAX_EXTRA;
        for (id, name) in open
            .registered()
            .filter(|(_, name)| formats::portable(name))
        {
            if raw.payload.formats.len() == formats::MAX_FORMATS {
                return Err("剪贴板附加格式数量超限".into());
            }
            let data = open.read(id, remaining)?;
            remaining -= data.len();
            raw.payload.formats.insert(name, data);
        }
        raw.image = self.read_image(&open, attempts)?;
        Ok(raw)
    }

    fn read_image(
        &self,
        open: &Opened<'_>,
        attempts: u8,
    ) -> Result<Option<(Vec<u8>, bool)>, String> {
        let mut result = Ok(None);
        // If a producer's PNG is malformed, try a different representation
        // on retry without holding multiple full-size images at once.
        let mut candidates = [self.png, self.png_mime, DIB_V5, DIB];
        candidates.rotate_left(usize::from(4 - attempts));
        for id in candidates {
            if !open.available(id) {
                continue;
            }
            let dib = id == DIB_V5 || id == DIB;
            match open.read(id, bitmap::MAX_BYTES + if dib { 4096 } else { 0 }) {
                Ok(data) => return Ok(Some((data, dib))),
                Err(err) => result = Err(err),
            }
        }
        result
    }

    fn prepare(&self, data: &Payload, plain: bool) -> Result<Vec<Block>, String> {
        let mut blocks = Vec::new();
        if data.sensitive {
            blocks.push(Block::new(self.sensitive, &[0; 4])?);
            blocks.push(Block::new(self.history, &[0; 4])?);
        }
        let markers = blocks.len();
        let image_only =
            plain && data.text.is_empty() && data.files.is_empty() && !data.image.is_empty();
        if plain && !data.files.is_empty() {
            blocks.push(Block::new(TEXT, &formats::wide(&data.files.join("\n"))?)?);
        } else if !image_only && !data.text.is_empty() {
            blocks.push(Block::new(TEXT, &formats::wide(&data.text)?)?);
        } else if plain && !image_only && !data.html.is_empty() {
            let fallback = formats::plain_html(&data.html)?;
            if !fallback.is_empty() {
                blocks.push(Block::new(TEXT, &formats::wide(&fallback)?)?);
            }
        }
        if !plain && !data.files.is_empty() {
            blocks.push(Block::new(FILES, &formats::drop_files(&data.files)?)?);
        }
        if !plain && !data.html.is_empty() {
            blocks.push(Block::new(self.html, &formats::cf_html(&data.html)?)?);
        }
        if (!plain || image_only) && !data.image.is_empty() {
            let dib = bitmap::to_dibv5(&data.image)?;
            blocks.push(Block::new(self.png, &data.image)?);
            blocks.push(Block::new(DIB_V5, &dib)?);
        }
        if !plain {
            let mut remaining = formats::MAX_EXTRA;
            if data.formats.len() > formats::MAX_FORMATS {
                return Err("剪贴板附加格式超限".into());
            }
            for (name, data) in &data.formats {
                if data.is_empty() || !formats::portable(name) {
                    continue;
                }
                if data.len() > remaining {
                    return Err("剪贴板附加格式超限".into());
                }
                remaining -= data.len();
                blocks.push(Block::new(register(name)?, data)?);
            }
        }
        if blocks.len() == markers {
            return Err(if plain {
                "此记录没有纯文本内容"
            } else {
                "此记录没有可复制内容"
            }
            .into());
        }
        blocks.push(Block::new(self.writeback, &self.marker)?);
        Ok(blocks)
    }
}

pub(crate) fn confirmation_sequence() -> u32 {
    sequence()
}

fn unchanged(original: u32, current: u32) -> Result<(), String> {
    if original == 0 || original != current {
        return Err("剪贴板已更改，已取消写入".into());
    }
    Ok(())
}

impl Clipboard {
    /// With no target this is deliberately copy-only. A paste must still
    /// belong to the same visible foreground window when input is sent.
    pub fn write(
        &mut self,
        data: &Payload,
        plain: bool,
        target: Option<Foreground>,
        original: u32,
    ) -> Result<(), String> {
        self.owner.pump();
        // The sequence was sampled at the user's confirmation, before the
        // focus handoff, queue wait and database read.
        unchanged(original, sequence())?;
        let blocks = self.formats.prepare(data, plain)?;
        let mut helper = None;
        if let Some(target) = target {
            await_target(target)?;
            if self.admin_paste && admin::needed(target) {
                check_paste(target.can_paste(), modifiers_held(), original == sequence())?;
                // UAC can be declined. Keep the clipboard untouched until the
                // one-shot helper has started and proved its process identity.
                helper = Some(admin::Permit::request(&self.owner, &self.shutdown)?);
                await_target(target)?;
            }
        }
        let mut tries = 8;
        let open = loop {
            if let Some(open) = self.owner.open() {
                break open;
            }
            tries -= 1;
            if tries == 0 {
                return Err("系统剪贴板正忙".into());
            }
            thread::sleep(Duration::from_millis(25));
            self.owner.pump();
        };
        // Copy-only requests also yield to a newer write during preparation.
        unchanged(original, sequence())?;
        if let Some(target) = target {
            check_paste(target.can_paste(), modifiers_held(), original == sequence())?;
        }
        if self.shutdown.load(Ordering::Acquire) {
            return Err("MT 正在退出，已取消操作".into());
        }
        open.replace(blocks)?;
        drop(open);
        // A writer can win the race immediately after CloseClipboard.
        // Ignore this sequence only while our HWND still owns it.
        let written = sequence();
        if !self.owner.owns_clipboard() {
            return Err("剪贴板已被其他程序更改".into());
        }
        self.watch = Watch::ignore(written);
        if let Some(target) = target {
            check_paste(target.can_paste(), modifiers_held(), written == sequence())?;
            if let Some(helper) = helper {
                helper.confirm(target, written, &self.owner, &self.shutdown)?;
            } else {
                paste()?;
            }
        }
        Ok(())
    }
}

fn check_paste(current: bool, held: bool, unchanged: bool) -> Result<(), String> {
    if !current {
        return Err(LOST_FOCUS.into());
    }
    if held {
        return Err("请松开修饰键后重试".into());
    }
    if !unchanged {
        return Err("剪贴板已更改，已取消粘贴".into());
    }
    Ok(())
}

fn modifiers_held() -> bool {
    [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
        .iter()
        // SAFETY: check only the current modifier down bits.
        .any(|&key| unsafe { GetAsyncKeyState(key.into()) < 0 })
}

fn await_target(target: Foreground) -> Result<(), String> {
    let start = Instant::now();
    // Search can return focus asynchronously. Allow a brief handoff from
    // our own process only, never wait through a third foreground app.
    while !target.can_paste() {
        if Foreground::capture().is_some() || start.elapsed() >= Duration::from_millis(150) {
            return Err(LOST_FOCUS.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    while modifiers_held() {
        if !target.can_paste() {
            return Err(LOST_FOCUS.into());
        }
        if start.elapsed() >= Duration::from_millis(1500) {
            return Err("请松开修饰键后重试".into());
        }
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

fn paste() -> Result<(), String> {
    let key = |code, up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                ..Default::default()
            },
        },
    };
    let events = [
        key(VK_CONTROL, false),
        key(VK_V, false),
        key(VK_V, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: supply a contiguous array of initialized keyboard inputs.
    // Clean up only keys whose down events were actually inserted.
    let send = |batch: &[INPUT]| unsafe {
        SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    match send(&events) {
        4 => Ok(()),
        sent => {
            match sent {
                1 | 3 => {
                    send(&events[3..]);
                }
                2 => {
                    send(&events[2..]);
                }
                _ => {}
            }
            Err("未能自动粘贴，内容已复制".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_after_confirmation_or_unknown_sequence_cancels_write() {
        assert!(unchanged(100, 100).is_ok());
        assert!(unchanged(100, 101).is_err());
        assert!(unchanged(0, 0).is_err());
    }

    #[test]
    fn watch_ignores_startup_repeats_and_data_copied_during_pause() {
        let mut watch = Watch::ignore(41);
        assert!(!watch.pending(41, true));
        assert!(watch.pending(42, true));
        assert!(watch.finish(42, Err("busy".into())).unwrap().is_none());
        assert!(watch.pending(42, true));
        assert!(!watch.pending(42, false));
        assert!(!watch.pending(43, false));
        assert!(!watch.pending(43, true));
        assert!(watch.pending(44, true));
        let data = Payload {
            text: "copy".into(),
            ..Default::default()
        };
        assert_eq!(
            watch
                .finish(
                    44,
                    Ok(Snapshot {
                        text: formats::wide(&data.text).unwrap(),
                        ..Default::default()
                    })
                )
                .unwrap(),
            Some(Capture {
                payload: data,
                pixels: None
            })
        );
        assert!(!watch.pending(44, true));
    }

    #[test]
    fn stale_render_is_discarded_and_retries_are_bounded() {
        let mut watch = Watch::ignore(0);
        assert!(watch.pending(1, true));
        let stale = Snapshot {
            text: formats::wide("old").unwrap(),
            ..Default::default()
        };
        assert!(watch.finish(2, Ok(stale)).unwrap().is_none());
        for attempt in 1..=4 {
            assert!(watch.pending(2, true));
            assert_eq!(watch.finish(2, Err("busy".into())).is_err(), attempt == 4);
        }
        assert!(!watch.pending(2, true));
        assert!(watch.pending(3, true));
    }

    #[test]
    fn excluded_content_and_invalid_history_flags_never_create_records() {
        assert!(permits_history(false, None));
        assert!(permits_history(false, Some(&1u32.to_le_bytes())));
        assert!(!permits_history(true, None));
        assert!(!permits_history(true, Some(&1u32.to_le_bytes())));
        assert!(!permits_history(false, Some(&[0; 4])));
        assert!(!permits_history(false, Some(&[])));
        assert!(!permits_history(false, Some(&[1])));
        assert_eq!(Snapshot::default().decode().unwrap(), None);
    }

    #[test]
    fn prepared_formats_keep_privacy_but_drop_rich_data_on_plain_copy() {
        // Fake format IDs. Preparation only allocates process-local blocks.
        // No clipboard, real desktop or application input is used.
        let formats = Formats {
            html: 101,
            png: 102,
            png_mime: 103,
            sensitive: 104,
            history: 105,
            writeback: 106,
            marker: [7; 16],
        };
        let ids = |data: &Payload, plain| {
            formats
                .prepare(data, plain)
                .map(|blocks| blocks.iter().map(|block| block.id).collect::<Vec<_>>())
        };
        let mut data = Payload {
            sensitive: true,
            ..Default::default()
        };
        assert!(ids(&data, false).is_err());
        data.html = b"<b>rich</b>".to_vec();
        data.text = "rich".into();
        data.formats
            .insert("Preferred DropEffect".into(), vec![2, 0, 0, 0]);
        assert_eq!(ids(&data, false).unwrap(), [104, 105, TEXT, 101, 106]);
        assert_eq!(ids(&data, true).unwrap(), [104, 105, TEXT, 106]);
        data.image = vec![1, 2, 3];
        assert_eq!(ids(&data, true).unwrap(), [104, 105, TEXT, 106]);
        data = Payload::default();
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut data.image)
            .write_image(&[1, 2, 3, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(ids(&data, true).unwrap(), [102, DIB_V5, 106]);
        data = Payload {
            files: vec![r"D:\example.txt".into()],
            ..Default::default()
        };
        assert_eq!(ids(&data, false).unwrap(), [FILES, 106]);
        assert_eq!(ids(&data, true).unwrap(), [TEXT, 106]);
        data = Payload::default();
        data.formats.insert("Rich Text Format".into(), vec![1]);
        assert!(ids(&data, true).is_err());
    }

    #[test]
    fn paste_requires_same_foreground_unchanged_clipboard_and_no_modifiers() {
        assert!(check_paste(true, false, true).is_ok());
        assert!(check_paste(false, false, true).is_err());
        assert!(check_paste(true, true, true).is_err());
        assert!(check_paste(true, false, false).is_err());
    }
}
