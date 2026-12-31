use super::*;
use crate::platform::windows::fit_to_pixels;

const PADDING: f32 = 12.0;
const HEADER: f32 = 16.0;
const LINE_HEIGHT: f32 = 21.0;
const CHROME_HEIGHT: f32 = 10.0 + HEADER + 6.0 + PADDING;
const SIDE_GAP: f32 = 8.0;
const MIN_CONTENT: f32 = 160.0;

#[derive(Clone, PartialEq)]
pub(super) struct Preview {
    pub(super) item: Clip,
    body: std::sync::Arc<str>,
    masked: bool,
}

impl Preview {
    fn new(item: Clip, mask_sensitive: bool) -> Self {
        let masked = mask_sensitive && item.content == Content::Sensitive;
        let body = match &item.content {
            Content::File { paths, .. } => paths.clone(),
            _ if masked => "••••••••  敏感内容已遮蔽".into(),
            _ => item.text.clone(),
        };
        Self { item, body, masked }
    }

    fn info(&self, stamp: DateTime<Local>) -> String {
        let kind = match &self.item.content {
            Content::Rich => "富文本",
            Content::Formats => "应用专用内容",
            _ => self.item.kind().label(),
        };
        let detail = match &self.item.content {
            Content::Photo(photo) => {
                let (w, h) = photo.dimensions();
                format!(" · {w} × {h}")
            }
            Content::Formats => String::new(),
            _ if self.masked => String::new(),
            _ => format!(
                " · {} 字符 · {} 行",
                self.body.chars().count(),
                self.body.split('\n').count()
            ),
        };
        format!("{kind}{detail} · {}", stamp.format("%Y-%m-%d %H:%M:%S"))
    }

    fn layout(&self, area: Bounds<Points>, panel: Bounds<Points>, scale: f32) -> Layout {
        // On a short or highly scaled screen neither side may have the
        // usual width. Reflow in the larger gap before covering any cards.
        let space = (panel.left() - area.left())
            .0
            .max((area.right() - panel.right()).0)
            - SIDE_GAP
            - 2.0 * PADDING;
        let mut width = (panel.size.width.0 - 2.0 * PADDING)
            .clamp(200.0, 360.0)
            .min((area.size.width.0 - 2.0 * PADDING).max(1.0));
        if space >= MIN_CONTENT {
            width = width.min(space);
        }
        let (content_width, height) = match &self.item.content {
            Content::Photo(photo) => {
                let (w, h) = photo.dimensions();
                let scaled = (w as f32 / scale).min(width);
                (
                    scaled,
                    (h as f32 * scaled / w as f32)
                        .round()
                        .max(1.0 / scale)
                        .min(h as f32 / scale),
                )
            }
            _ => {
                // Estimate the first frame only. NSH reports the wrapped text's
                // actual height after shaping, including explicit blank lines.
                let mut lines = 0.0;
                for line in self.body.split('\n') {
                    if line.len() > 8192 {
                        lines = panel.size.height.0 / LINE_HEIGHT;
                        break;
                    }
                    lines += (measure_text("14px Segoe UI", line).0 / width)
                        .ceil()
                        .max(1.0);
                    if lines * LINE_HEIGHT >= panel.size.height.0 {
                        break;
                    }
                }
                (width, lines * LINE_HEIGHT)
            }
        };
        let width = content_width.max(MIN_CONTENT).min(width) + 2.0 * PADDING;
        Layout {
            prefer_left: true,
            area,
            scale,
            panel,
            width,
            content_width,
            height,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    prefer_left: bool,
    area: Bounds<Points>,
    scale: f32,
    panel: Bounds<Points>,
    width: f32,
    content_width: f32,
    height: f32,
}

impl Layout {
    fn bounds(self, measured: Option<f32>) -> Bounds<Points> {
        let width = self.width.min(self.area.size.width.0);
        let y = self
            .panel
            .top()
            .0
            .max(self.area.top().0)
            .min(self.area.bottom().0 - 1.0);
        let height = (measured.unwrap_or(self.height).ceil().max(22.0) + CHROME_HEIGHT)
            .min(self.panel.size.height.0)
            .min(self.area.bottom().0 - y);
        let left = self.panel.left().0 - SIDE_GAP - width;
        let right = self.panel.right().0 + SIDE_GAP;
        let left_room = ((left - self.area.left().0) * self.scale).round();
        let right_room = ((self.area.right().0 - right - width) * self.scale).round();
        let use_left = match (left_room >= 0.0, right_room >= 0.0) {
            (true, true) => self.prefer_left,
            (false, false) if left_room == right_room => self.prefer_left,
            _ => left_room > right_room,
        };
        let x = if use_left { left } else { right };
        fit_to_pixels(
            Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
            self.area,
            self.scale,
        )
    }
}

fn progress(offset: f32, range: f32) -> String {
    if range < 1.0 {
        String::new()
    } else {
        format!(
            "{}%",
            (100.0 * offset / range).clamp(0.0, 100.0).round() as u32
        )
    }
}

fn reading_offset(previous: Option<(f32, f32)>, offset: f32, range: f32) -> f32 {
    if let Some((old_offset, old_range)) = previous
        && old_range >= 1.0
        && range >= 1.0
        && (old_range - range).abs() >= 1.0
    {
        return (old_offset / old_range).clamp(0.0, 1.0) * range;
    }
    offset
}

impl Board {
    pub(super) fn clear_preview(self) {
        self.leave_card();
        self.preview_token
            .replace(self.preview_token.get().wrapping_add(1));
        self.requested_preview.replace(None);
        self.preview.set(None);
        self.held.replace(false);
        self.stop_preview_wheel();
    }

    pub(super) fn leave_card(self) {
        // Keep the existing preview across gaps between cards. The list
        // owns dismissal, so moving between adjacent rows never flashes.
        if let Some(task) = self.pending.replace(None) {
            task.cancel();
        }
    }

    pub(super) fn hover_preview(self, id: usize) {
        if self.held.get() || !self.shell.clips.prefs.get_untracked().hover_preview {
            return;
        }
        self.leave_card();
        if self.preview.get_untracked().is_some() || self.requested_preview.get().is_some() {
            self.show_preview(id);
        } else {
            let delay = self.owner.run(|| {
                set_timeout(Duration::from_millis(180), move || {
                    self.pending.replace(None);
                    self.show_preview(id);
                })
            });
            self.pending.replace(Some(delay));
        }
    }

    pub(super) fn show_preview(self, id: usize) {
        self.leave_card();
        if !self.shell.clipboard.get_untracked()
            || self.shell.settings.get_untracked()
            || self.shell.editing.get_untracked()
            || self.help.get_untracked()
            || self.menu.get_untracked().is_some()
            || self.requested_preview.get() == Some(id)
        {
            return;
        }
        let token = self.preview_token.get().wrapping_add(1);
        self.preview_token.replace(token);
        self.requested_preview.replace(None);
        if self
            .preview
            .with_untracked(|p| p.as_ref().is_some_and(|p| p.item.id == id))
        {
            return;
        }
        let Some(item) = self.history.with_untracked(|h| h.clip(id)) else {
            return;
        };
        self.stop_preview_wheel();
        if self.send(ClipCommand::Preview(token, item)) {
            self.requested_preview.replace(Some(id));
        }
    }

    pub(super) fn present_preview(self, item: Clip) {
        self.requested_preview.replace(None);
        self.preview_offset.replace(0.0);
        self.stop_preview_wheel();
        self.preview.set(Some(Preview::new(
            item,
            self.shell.clips.prefs.get_untracked().mask_sensitive,
        )));
    }

    pub(super) fn preview_window(self) -> impl IntoElement {
        let layout = computed(move || {
            let record = self.preview.get()?;
            let window = self.shell.window(Panel::Clipboard)?.state()?;
            let panel = window.content_bounds;
            let display = displays::for_window(window)?;
            let mut layout = record.layout(display.visible_bounds, panel, display.scale_factor);
            layout.prefer_left = self.shell.clips.prefs.get().preview_left;
            Some((display.id, layout))
        });
        when(
            move || layout.with(Option::is_some),
            move || {
                let measured = signal(None::<(usize, Size<Points>)>);
                let Some((display, first)) = layout.get_untracked() else {
                    return view().into_element();
                };
                let bounds = first.bounds(None);
                let mut attrs = frameless();
                attrs.activate = Some(false);
                attrs.focusable = Some(false);
                attrs.resizable = Some(false);
                attrs.close_on_blur = Some(false);
                attrs.close_on_escape = Some(false);
                desktop::window()
                    .id("clipboard-preview")
                    .title("MT · 剪贴板预览")
                    // NSH keeps the Windows frame styles needed for DWM
                    // corners and shadow on a frameless Panel, but not a Popup.
                    .kind(WindowKind::Panel)
                    .parent("clipboard")
                    .display(display)
                    .attributes(attrs)
                    .restore_bounds(false)
                    .default_size(bounds.size)
                    .default_position(WindowPosition::At(bounds.origin))
                    .content(move || {
                        install_chrome();
                        let entrance = nsh_core::element::motion().entering(reveal());
                        let window = desktop::current_window();
                        effect(move || {
                            let Some(record) = self.preview.get() else {
                                return;
                            };
                            let Some((_, layout)) = layout.get() else {
                                return;
                            };
                            let height = measured
                                .get()
                                .filter(|(id, size)| {
                                    *id == record.item.id
                                        && (size.width.0 - layout.content_width).abs()
                                            * layout.scale
                                            <= 1.0
                                })
                                .map(|(_, size)| size.height.0);
                            let bounds = layout.bounds(height);
                            window.set_bounds(WindowFrame {
                                x: Some(bounds.origin.x),
                                y: Some(bounds.origin.y),
                                width: Some(bounds.size.width),
                                height: Some(bounds.size.height),
                                ..WindowFrame::default()
                            });
                        });
                        view()
                            .flex_1()
                            .font_family(FONT)
                            .bg(SURFACE)
                            .text_color(INK)
                            .text_size(px(14.0))
                            .pt(px(10.0))
                            .px(px(PADDING))
                            .pb(px(PADDING))
                            .on_aux_click(move |e: &AuxClickEvent| self.side_scroll(e))
                            .bind_motion(&entrance)
                            .child(dynamic(move || {
                                let record = self.preview.get()?;
                                Some(self.preview_content(record, measured, move || {
                                    layout.get().map_or(first, |(_, layout)| layout)
                                }))
                            }))
                    })
                    .into_element()
            },
        )
    }

    fn preview_content(
        self,
        record: Preview,
        measured: Signal<Option<(usize, Size<Points>)>>,
        layout: impl Fn() -> Layout + Copy + 'static,
    ) -> impl IntoElement {
        let mut info = record.info(self.stamp(&record.item));
        if let Some(action) = record.item.open_action() {
            let prefs = self.shell.clips.prefs.get_untracked();
            let mouse = match prefs.open_mouse.as_str() {
                "middle" => "中键",
                "right" => "右键",
                _ => "",
            };
            let keys = [prefs.open_key.as_str(), mouse]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            if !keys.is_empty() {
                info = format!("{} {} · {}", keys.join(" / "), action, info);
            }
        }
        let item = record.item.clone();
        let percent = signal(String::new());
        // The same record can reflow on a narrower display. Preserve its
        // reading progress, while a new record starts with no prior offset.
        let reading = stored(None);
        let reflow = stored(None::<Spawned<()>>);
        let owner = Owner::current();
        watch_scroll(
            move || self.preview_body.node(),
            move |e: &ScrollEvent| {
                if let Some(task) = reflow.replace(None) {
                    task.cancel();
                }
                let range = e.content_size.height.0 - e.size.height.0;
                let offset = reading_offset(reading.get(), e.offset.y.0, range);
                reading.replace(Some((offset, range)));
                if (offset - e.offset.y.0).abs() >= 0.5 {
                    self.stop_preview_wheel();
                    // WM_DPICHANGED produces intermediate viewport sizes.
                    // A scroll sent for one can arrive after the final layout.
                    let task = owner.run(|| {
                        set_timeout(Duration::from_millis(100), move || {
                            reflow.replace(None);
                            self.preview_body
                                .scroll_to(point(px(0.0), px(offset)), false);
                        })
                    });
                    reflow.replace(Some(task));
                }
                self.preview_offset.replace(offset);
                percent.set(progress(offset, range));
            },
        );
        let body = match item.content {
            Content::Photo(photo) => image(card::image_source(photo))
                .label(item.text.to_string())
                .w(move || px(layout().content_width))
                .h(move || px(layout().height))
                .flex_shrink_0()
                .object_fit(ResizeMode::Contain)
                .rounded(RADIUS)
                .into_element(),
            _ => text(record.body.to_string())
                .line_height(px(LINE_HEIGHT))
                .flex_shrink_0()
                .w_full()
                .on_layout(move |b: &Bounds<Points>| measured.set(Some((item.id, b.size))))
                .into_element(),
        };
        view()
            .flex_1()
            .gap(px(6.0))
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(HEADER))
                    .flex_shrink_0()
                    .text_color(MUTED)
                    .text_size(px(11.0))
                    .child(text(info).flex_1().truncate())
                    .child(text(move || percent.get()).flex_shrink_0()),
            )
            .child(
                scroll()
                    .key(item.id.to_string())
                    .element_ref(&self.preview_body)
                    .flex_1()
                    .smooth_wheel(true)
                    .on_wheel(move |_: &WheelEvent| self.stop_wheel())
                    .scrollbar(false)
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn sample(id: usize) -> Preview {
        Preview::new(History::sample().clip(id).unwrap(), true)
    }

    #[test]
    fn preview_keeps_the_panel_top_and_flips_at_the_left_edge() {
        let area = rect(-1500.0, 50.0, 1500.0, 1000.0);
        let panel = rect(-760.0, 150.0, 344.0, 516.0);
        let layout = sample(15).layout(area, panel, 1.0);
        assert_eq!(layout.bounds(None), rect(-1112.0, 150.0, 344.0, 516.0));
        assert_eq!(layout.bounds(Some(21.0)), rect(-1112.0, 150.0, 344.0, 66.0));
        let edge = rect(-1500.0, 550.0, 344.0, 516.0);
        assert_eq!(
            sample(15).layout(area, edge, 1.0).bounds(None),
            rect(-1148.0, 550.0, 344.0, 500.0)
        );
        let narrow = rect(-200.0, -50.0, 210.0, 310.0);
        assert_eq!(sample(15).layout(narrow, narrow, 1.0).bounds(None), narrow);
    }

    #[test]
    fn preview_follows_the_panel_across_screen_origins_scales_and_edges() {
        use nsh_core::desktop::{Display, DisplayId};
        let primary = rect(0.0, 0.0, 1920.0, 1080.0);
        let other = rect(-1200.0, -300.0, 1200.0, 960.0);
        let work = rect(-1200.0, -260.0, 1200.0, 920.0);
        let mut displays = [
            Display::new(DisplayId(1), primary, primary, true),
            Display::new(DisplayId(2), other, work, false),
        ];
        displays[1].scale_factor = 1.25;
        let item = sample(15);
        for (x, y, expected, scale) in [
            (900.0, 100.0, 548.0, 1.0),
            (-1200.0, -210.4, -848.0, 1.25),
            (-344.0, 90.0, -696.0, 1.25),
            (0.0, 90.0, 352.0, 1.0),
        ] {
            let panel = rect(x, y, 344.0, 516.0);
            let display = displays::resolve(&displays, None, panel).unwrap();
            assert_eq!(display.scale_factor, scale);
            let layout = item.layout(display.visible_bounds, panel, display.scale_factor);
            let bounds = layout.bounds(None);
            assert_eq!(bounds.left(), px(expected));
            assert!((bounds.top().0 - y).abs() <= 0.5 / scale + 0.001);
            assert_eq!(bounds.size.height.0 * scale, 516.0 * scale);
        }
        let offscreen = rect(-20.0, -900.0, 344.0, 516.0);
        assert_eq!(
            displays::resolve(&displays, None, offscreen).unwrap().id,
            DisplayId(2)
        );
    }

    #[test]
    fn narrow_display_reflows_on_the_wider_side_without_covering_the_panel() {
        let area = rect(-800.0, 40.0, 800.0, 600.0);
        let panel = rect(-616.0, 60.0, 344.0, 516.0);
        let layout = sample(15).layout(area, panel, 1.5);
        assert_eq!(layout.content_width, 240.0);
        assert_eq!(layout.bounds(None), rect(-264.0, 60.0, 264.0, 516.0));
        let panel = rect(-528.0, 60.0, 344.0, 516.0);
        let mut layout = sample(15).layout(area, panel, 1.5);
        layout.prefer_left = false;
        assert_eq!(layout.bounds(None), rect(-800.0, 60.0, 264.0, 516.0));
    }

    #[test]
    fn fit_to_width_preserves_the_entire_image_height_without_upsampling() {
        let area = rect(0.0, 0.0, 1920.0, 1040.0);
        let panel = rect(700.0, 50.0, 344.0, 516.0);
        let tall = sample(15).layout(area, panel, 1.5);
        assert_eq!((tall.content_width, tall.height), (320.0, 1138.0));
        let wide = sample(2).layout(area, panel, 1.0);
        assert_eq!((wide.content_width, wide.height), (320.0, 214.0));
        let scaled = sample(15).layout(area, panel, 4.0);
        assert_eq!((scaled.content_width, scaled.height), (270.0, 960.0));
    }

    #[test]
    fn reflow_retains_reading_position_but_switching_records_starts_over() {
        let old = Some((300.0, 600.0));
        assert_eq!(reading_offset(old, 300.0, 1000.0), 500.0);
        assert_eq!(reading_offset(old, 100.0, 100.0), 50.0);
        assert_eq!(reading_offset(old, 320.0, 600.0), 320.0);
        assert_eq!(reading_offset(None, 0.0, 1000.0), 0.0);
        assert_eq!(reading_offset(Some((0.0, 0.0)), 0.0, 600.0), 0.0);
    }

    #[test]
    fn progress_only_appears_for_overflow_and_stays_in_range() {
        assert_eq!(progress(0.0, 0.0), "");
        assert_eq!(progress(-2.0, 90.0), "0%");
        assert_eq!(progress(60.0, 90.0), "67%");
        assert_eq!(progress(100.0, 90.0), "100%");
    }

    #[test]
    fn metadata_matches_displayed_text_and_does_not_reveal_masked_details() {
        let now = Local::now();
        let text = sample(14);
        assert!(text.info(now).contains("1000 字符 · 41 行"));
        assert!(include_str!("../../../prototypes/clipboard.js").contains(text.body.as_ref()));
        let files = sample(11);
        assert!(files.body.ends_with("应用图标.svg"));
        assert!(files.info(now).contains("3 行"));
        let masked = sample(12);
        assert!(!masked.body.contains("053297"));
        assert!(!masked.info(now).contains("字符"));
        assert!(!masked.info(now).contains('行'));
    }
}
