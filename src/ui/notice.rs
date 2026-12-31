use super::*;
use nsh_core::PointerEvents;

const NOTICE_HEIGHT: f32 = 38.0;
const MARGIN: f32 = 12.0;

fn bottom_inset(panel: Panel) -> f32 {
    let footer = match panel {
        Panel::Launcher | Panel::Clipboard => TAB_HEIGHT,
        Panel::Settings => preferences::FOOTER_HEIGHT,
    };
    footer + MARGIN
}

struct Notice {
    message: String,
    undo: Option<Rc<dyn Fn()>>,
    anchor: Option<(Panel, Bounds<Points>)>,
}

type Slot = Signal<Option<Rc<Notice>>>;

#[derive(Clone, Copy)]
pub(super) struct Notices {
    panels: [Slot; 3],
    detached: Slot,
}

impl Notices {
    pub fn new() -> Self {
        let slot = || signal_with(None, SignalEquals::Never);
        Self {
            panels: std::array::from_fn(|_| slot()),
            detached: slot(),
        }
    }

    pub fn has_detached(self) -> bool {
        self.detached.with_untracked(Option::is_some)
    }

    pub fn clear_detached(self) {
        self.detached.set(None);
    }
}

impl Shell {
    pub(super) fn notify(self, panel: Panel, message: impl Into<String>) {
        let (slot, anchor) = if self.visible(panel).get_untracked() {
            (self.notices.panels[panel as usize], None)
        } else {
            // Launching an item hides its panel immediately. Keep the demonstration
            // feedback at its last position without showing or activating it again.
            let anchor = self
                .window(panel)
                .and_then(|w| w.state())
                .map(|s| (panel, s.content_bounds));
            (self.notices.detached, anchor)
        };
        slot.set(Some(Rc::new(Notice {
            message: message.into(),
            undo: None,
            anchor,
        })));
    }

    pub(super) fn undo(self, panel: Panel, message: impl Into<String>, f: impl Fn() + 'static) {
        self.notices.panels[panel as usize].set(Some(Rc::new(Notice {
            message: message.into(),
            undo: Some(Rc::new(f)),
            anchor: None,
        })));
    }

    // Tray and background service messages have no originating control.
    pub(super) fn feedback(self, message: impl Into<String>) {
        if self.lock.active.get_untracked() {
            return;
        }
        let panels = [Panel::Settings, Panel::Launcher, Panel::Clipboard];
        let target = panels
            .into_iter()
            .filter(|&p| self.visible(p).get_untracked())
            .max_by_key(|&p| {
                self.window(p)
                    .and_then(|w| w.state())
                    .is_some_and(|s| s.focused)
            });
        if let Some(panel) = target {
            self.notify(panel, message);
        } else {
            self.notices.detached.set(Some(Rc::new(Notice {
                message: message.into(),
                undo: None,
                anchor: None,
            })));
        }
    }
}

fn current(slot: Slot) -> Option<Rc<Notice>> {
    let item = slot.get()?;
    let duration = if item.undo.is_some() { 4400 } else { 1700 };
    let pending = Rc::downgrade(&item);
    drop(set_timeout(Duration::from_millis(duration), move || {
        if slot.with_untracked(|n| {
            n.as_ref()
                .is_some_and(|it| pending.ptr_eq(&Rc::downgrade(it)))
        }) {
            slot.set(None);
        }
    }));
    Some(item)
}

pub(super) fn overlay(shell: Shell, panel: Panel) -> impl IntoElement {
    let slot = shell.notices.panels[panel as usize];
    effect(move || {
        if !shell.visible(panel).get() {
            slot.set(None);
        }
    });
    dynamic(move || {
        let item = current(slot)?;
        let entrance = nsh_core::element::motion().entering(reveal());
        let mut row = view()
            .window_drag(false)
            .max_w_full()
            .h(px(NOTICE_HEIGHT))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .px_3()
            .rounded(px(8.0))
            .bg(CHROME)
            .border_1()
            .border_color(LINE)
            .shadow_lg()
            .text_color(INK)
            .font_family(FONT)
            .text_size(px(13.0))
            .bind_motion(&entrance)
            .child(text(item.message.clone()).min_w(px(0.0)).truncate());
        if let Some(undo) = item.undo.clone() {
            row = row.child(
                button()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_color(ACCENT)
                    .cursor_pointer()
                    .h(px(32.0))
                    .on_press(move || {
                        slot.set(None);
                        undo();
                    })
                    .child(svg(ImageSrc::svg_markup(icon!("undo-2"))).size(px(15.0)))
                    .child(text("撤销")),
            );
        }
        Some(
            view()
                .absolute()
                .left(px(MARGIN))
                .right(px(MARGIN))
                .bottom(px(bottom_inset(panel)))
                .items_center()
                .pointer_events(PointerEvents::BoxNone)
                .child(row),
        )
    })
}

pub(super) fn detached(shell: Shell) -> impl IntoElement {
    dynamic(move || {
        let item = current(shell.notices.detached)?;
        let mut attrs = frameless();
        attrs.activate = Some(false);
        attrs.focusable = Some(false);
        attrs.resizable = Some(false);
        attrs.close_on_blur = Some(false);
        let (area, inset) = match item.anchor {
            Some((panel, bounds)) => (bounds, bottom_inset(panel)),
            None => (work_area()?, MARGIN),
        };
        let max_width = (area.size.width.0 - 2.0 * MARGIN).clamp(84.0, 420.0);
        let width = (measure_text("13px Segoe UI", &item.message).0 + 36.0)
            .ceil()
            .clamp(84.0, max_width);
        let origin = point(
            area.center().x - px(width * 0.5),
            area.bottom() - px(inset + NOTICE_HEIGHT),
        );
        Some(
            desktop::window()
                .id("notice")
                .title("MT · 提示")
                .kind(WindowKind::Panel)
                .restore_bounds(false)
                .default_size(size(px(width), px(NOTICE_HEIGHT)))
                .default_position(WindowPosition::At(origin))
                .attributes(attrs)
                .content(move || {
                    install_chrome();
                    view()
                        .flex_1()
                        .bg(CHROME)
                        .text_color(INK)
                        .font_family(FONT)
                        .text_size(px(13.0))
                        .items_center()
                        .justify_center()
                        .px_3()
                        .child(text(item.message.clone()).max_w_full().truncate())
                }),
        )
    })
}
