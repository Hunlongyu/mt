//! GUI-thread-only feedback. Releasing, cancelling and starting a new
//! stroke all retire the previous visual state without a queued repaint.
mod layer;
mod trail;

use crate::gestures::{Point, TRAIL_RGB};
use layer::Layer;
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{Common::D2D1_COLOR_F, D2D1_DRAW_TEXT_OPTIONS_NO_SNAP},
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_RANGE, DWRITE_WORD_WRAPPING_NO_WRAP,
                DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout1,
            },
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW,
            },
        },
    },
    core::{Interface, PCWSTR, Result, w},
};
use std::time::{Duration, Instant};
use windows_numerics::Vector2;

#[derive(Default)]
pub(super) struct GestureOverlay {
    line: Layer,
    caption: Layer,
    last_label: Option<(Screen, String)>,
    fading: Option<Instant>,
}

impl GestureOverlay {
    pub(super) fn show(&mut self, points: &[Point], trail: bool, label: Option<&str>) {
        let label = label.filter(|s| !s.is_empty());
        if (trail && points.len() < 2) || (!trail && label.is_none()) {
            self.clear();
            return;
        }
        let Some(screen) = points.last().and_then(Screen::at) else {
            self.clear();
            return;
        };
        if self.fading.is_some() {
            self.clear();
        }
        if !trail || trail::paint(&mut self.line, points, screen.scale).is_err() {
            self.line = Layer::default();
        }
        let Some(text) = label else {
            self.caption = Layer::default();
            self.last_label = None;
            return;
        };
        if self
            .last_label
            .as_ref()
            .is_some_and(|(s, t)| *s == screen && t == text)
        {
            return;
        }
        if screen.paint_caption(&mut self.caption, text).is_ok() {
            self.last_label = Some((screen, text.to_owned()));
        } else {
            self.caption = Layer::default();
            self.last_label = None;
        }
    }

    pub(super) fn finish(&mut self, reduced_motion: bool) {
        if reduced_motion {
            self.clear();
        } else {
            self.fading.get_or_insert_with(Instant::now);
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn tick(&mut self) {
        let Some(started) = self.fading else { return };
        let elapsed = started
            .elapsed()
            .div_duration_f32(Duration::from_millis(150));
        let opacity = (255.0 * (1.0 - elapsed)).round() as u8;
        if opacity == 0
            || self.line.present(opacity).is_err()
            || self.caption.present(opacity).is_err()
        {
            self.clear();
        }
    }
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    let channel = |n| ((rgb >> n) & 255_u32) as f32 / 255.0;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.0,
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Screen {
    bounds: RECT,
    scale: f32,
}

impl Screen {
    fn at(&Point { x, y }: &Point) -> Option<Self> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dx, mut dy) = (96, 96);
        // SAFETY: all monitor queries write to local buffers. Place the
        // caption on the monitor containing the pointer, even mid-stroke.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return None;
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        }
        Some(Self {
            bounds: info.rcMonitor,
            scale: (dx as f32 / 96.0).clamp(1.0, 4.0),
        })
    }

    fn paint_caption(self, layer: &mut Layer, label: &str) -> Result<()> {
        let scale = self.scale;
        let screen = self.bounds;
        let width = screen.right - screen.left;
        let size = SIZE {
            cx: width.min((380.0 * scale).ceil() as i32),
            cy: (48.0 * scale).ceil() as i32,
        };
        let origin = POINT {
            x: screen.left + (width - size.cx) / 2,
            y: (screen.bottom - (160.0 * scale) as i32).max(screen.top),
        };
        layer.paint(origin, size, |target| {
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            let text: Vec<u16> = label.encode_utf16().collect();
            // SAFETY: DirectWrite copies the UTF-16 input and system font name.
            // All layout and drawing work stays on the overlay's owner thread.
            unsafe {
                SystemParametersInfoW(
                    SPI_GETNONCLIENTMETRICS,
                    metrics.cbSize,
                    Some((&raw mut metrics).cast()),
                    Default::default(),
                )?;
                let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                let format = factory.CreateTextFormat(
                    PCWSTR(metrics.lfMessageFont.lfFaceName.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    26.0 * scale,
                    w!("zh-CN"),
                )?;
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let layout =
                    factory.CreateTextLayout(&text, &format, size.cx as f32, size.cy as f32)?;
                if let Ok(spaced) = layout.cast::<IDWriteTextLayout1>() {
                    spaced.SetCharacterSpacing(
                        2.0 * scale,
                        2.0 * scale,
                        0.0,
                        DWRITE_TEXT_RANGE {
                            startPosition: 0,
                            length: text.len() as u32,
                        },
                    )?;
                }
                let rim = if label == "手势无动作" {
                    0x666666
                } else {
                    TRAIL_RGB
                };
                let brush = target.CreateSolidColorBrush(&color(rim), None)?;
                // Draw the outline first so thin white CJK strokes remain legible.
                let options = D2D1_DRAW_TEXT_OPTIONS_NO_SNAP;
                for i in 0..12 {
                    let (y, x) = (i as f32 * std::f32::consts::TAU / 12.0).sin_cos();
                    target.DrawTextLayout(
                        Vector2::new(x, y) * (1.5 * scale),
                        &layout,
                        &brush,
                        options,
                    );
                }
                brush.SetColor(&color(0xffffff));
                target.DrawTextLayout(Vector2::zero(), &layout, &brush, options);
            }
            Ok(())
        })
    }
}
