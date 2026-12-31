//! The settings preview uses the same draft as the unlock controls, never the password fields.
use super::*;
use crate::screen_lock::unlock_hint;

const COLORS: [(TextColor, &str); 5] = [
    (TextColor::White, "白色"),
    (TextColor::Blue, "蓝色"),
    (TextColor::Mint, "薄荷绿"),
    (TextColor::Gold, "金色"),
    (TextColor::Pink, "粉色"),
];

impl Draft {
    pub(super) fn display_page(self) -> impl IntoElement {
        let show_text = computed(move || self.config.with(|c| !c.display.blackout));
        scrolling(
            view()
                .gap_3()
                .child(
                    view().gap_2().child(self.preview_header()).child(
                        view()
                            .h(px(150.0))
                            .rounded(RADIUS)
                            .overflow_hidden()
                            .bg(AdaptiveColor::rgb(0, 0))
                            .child(when(show_text, move || self.preview())),
                    ),
                )
                .child(when(show_text, move || {
                    group()
                        .child(self.message())
                        .child(separator())
                        .child(setting(
                            "文字样式",
                            view().w(px(288.0)).child(select_choice(
                                move || self.config.with(|c| c.display.style),
                                move |style| self.config.update(|c| c.display.style = style),
                                [
                                    ("常规", TextStyle::Regular),
                                    ("粗体", TextStyle::Bold),
                                    ("斜体", TextStyle::Italic),
                                    ("粗斜体", TextStyle::BoldItalic),
                                ],
                            )),
                        ))
                        .child(separator())
                        .child(appearance::number_slider(
                            "字号",
                            self.size,
                            f64::from(MIN_SIZE),
                            f64::from(MAX_SIZE),
                            "px",
                            move |s| self.change_size(s),
                        ))
                        .child(separator())
                        .child(setting("文字颜色", self.colors()))
                })),
        )
    }

    fn set_blackout(self, on: bool) {
        if on && let Err(message) = self.config.with_untracked(|c| c.display.validate()) {
            self.error.set(message.into());
            return;
        }
        batch(|| {
            // The number being typed can be incomplete. Keep the last valid preview size.
            if on {
                self.size
                    .set(self.config.with_untracked(|c| c.display.size.to_string()));
            }
            self.config.update(|c| c.display.blackout = on);
            self.error.set(String::new());
        });
    }

    fn change_size(self, raw: String) {
        // Keep the last usable size in the preview while the number is incomplete.
        if let Some(size) = parse_size(&raw) {
            self.config.update(|c| c.display.size = size);
        }
        self.size.set(raw);
        self.error.set(String::new());
    }

    fn restore_display(self) {
        let display = Display::default();
        batch(|| {
            self.size.set(display.size.to_string());
            self.config.update(|c| c.display = display);
            self.error.set(String::new());
        });
    }

    fn preview_header(self) -> View {
        let unchanged = move || {
            let default = Display::default();
            self.config.with(|c| c.display == default)
                && self.size.get() == default.size.to_string()
        };
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(text("锁屏预览").font_weight(FontWeight::SEMIBOLD).flex_1())
            .gap_3()
            .child(module_switch(
                "全黑模式",
                switch_control(
                    "全黑模式",
                    move || self.config.with(|c| c.display.blackout),
                    move |on| self.set_blackout(on),
                ),
            ))
            .child(
                button()
                    .h(px(30.0))
                    .px_2()
                    .flex_row()
                    .gap_1()
                    .items_center()
                    .rounded(RADIUS)
                    .text_color(MUTED)
                    .cursor_pointer()
                    .disabled(unchanged)
                    .opacity(move || if unchanged() { 0.5_f32 } else { 1.0 })
                    .hover(|s| s.bg(HOVER))
                    .focus_visible(|s| s.border_1().border_color(ACCENT))
                    .on_press(move || self.restore_display())
                    .child(svg(ImageSrc::svg_markup(icon!("rotate-ccw"))).size(px(14.0)))
                    .child(text("恢复默认").text_size(px(13.0))),
            )
    }

    fn preview(self) -> View {
        let hint = computed(move || {
            self.config
                .with(|c| unlock_hint(&c.hotkey, self.password.get()))
        });
        let custom = computed(move || self.config.with(|c| c.display.text.trim().to_owned()));
        let style = computed(move || self.config.with(|c| c.display.style));
        view()
            .flex_1()
            .px_4()
            .gap_2()
            .justify_center()
            .child(dynamic(move || {
                let style = style.get();
                let label = text(move || {
                    let message = custom.get();
                    if message.is_empty() {
                        hint.get()
                    } else {
                        message
                    }
                })
                .text_center()
                .text_color(move || self.config.with(|c| screen::text_color(c.display.color)))
                .text_size(move || self.config.with(|c| px(f32::from(c.display.size))))
                .number_of_lines(move || {
                    self.config.with(|c| match c.display.size {
                        12..=22 => 4u32,
                        23..=29 => 3,
                        30..=42 => 2,
                        _ => 1,
                    })
                });
                let label = if style.bold() {
                    label.font_weight(FontWeight::BOLD)
                } else {
                    label
                };
                if style.italic() {
                    label.italic()
                } else {
                    label
                }
            }))
            .child(when(
                move || !custom.get().is_empty(),
                move || {
                    text(move || hint.get())
                        .text_center()
                        .text_size(px(14.0))
                        .text_color(MUTED.dark)
                },
            ))
    }

    fn message(self) -> View {
        view()
            .h(px(50.0))
            .flex_row()
            .items_center()
            .gap_4()
            .child(text("显示文字"))
            .child(
                input()
                    .label("显示文字")
                    .placeholder("留空时显示解锁提示")
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(32.0))
                    .px_2()
                    .bg(CHROME)
                    .text_color(INK)
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(LINE)
                    .focus(|s| s.border_color(ACCENT))
                    .max_length(MAX_TEXT as u32)
                    .value(move || self.config.with(|c| c.display.text.clone()))
                    .on_change(move |s: &str| {
                        self.config.update(|c| c.display.text = s.to_owned());
                        self.error.set(String::new());
                    }),
            )
            .child(
                text(move || {
                    self.config
                        .with(|c| format!("{}/{MAX_TEXT}", c.display.text.chars().count()))
                })
                .text_color(MUTED)
                .text_size(px(12.0)),
            )
    }

    fn colors(self) -> View {
        view()
            .flex_row()
            .gap_2()
            .items_center()
            .children(COLORS.map(|(color, label)| {
                let selected = move || self.config.with(|c| c.display.color == color);
                button()
                    .size(px(34.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .accessibility_label(Some(label.into()))
                    .selected(selected)
                    .border_2()
                    .border_color(move || {
                        if selected() {
                            ACCENT
                        } else {
                            AdaptiveColor::TRANSPARENT
                        }
                    })
                    .hover(|s| s.bg(HOVER))
                    .focus_visible(|s| s.border_color(INK))
                    .on_press(move || self.config.update(|c| c.display.color = color))
                    .child(
                        view()
                            .size(px(24.0))
                            .rounded_full()
                            .items_center()
                            .justify_center()
                            .bg(screen::text_color(color))
                            .border_1()
                            .border_color(INK.light.opacity(0.18))
                            .child(
                                svg(ImageSrc::svg_markup(icon!("check")))
                                    .size(px(16.0))
                                    .text_color(INK.light)
                                    .opacity(move || if selected() { 1.0_f32 } else { 0.0 }),
                            ),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackout_keeps_the_last_valid_style_and_does_not_bypass_unlock_validation() {
        with_preview(|ui| {
            let lock = ui.lock;
            lock.config.update(|c| {
                c.display.text = "稍后回来".into();
                c.display.style = TextStyle::Bold;
                c.display.color = TextColor::Mint;
            });
            lock.change_size("50".into());
            let previous = lock.config.get().display;
            lock.change_size(String::new());
            lock.set_blackout(true);
            assert!(lock.config.get().display.blackout && ui.changed());
            assert_eq!(lock.size.get(), "50");
            let launch = ui.shell.launcher_data.activation.get();
            assert!(lock.checked(ui, &launch));
            lock.password.set(true);
            assert!(!lock.checked(ui, &launch));
            assert!(lock.tab.get() == Tab::General);
            lock.set_blackout(false);
            assert_eq!(lock.config.get().display, previous);
            lock.set_blackout(true);
            lock.restore_display();
            assert_eq!(lock.config.get().display, Display::default());
            assert!(lock.password.get());
        });
    }

    #[test]
    fn incomplete_sizes_keep_the_last_preview_and_cannot_be_applied() {
        with_preview(|ui| {
            let lock = ui.lock;
            lock.change_size("32".into());
            for value in ["", "2", "73", "-1", "abc"] {
                lock.change_size(value.into());
                assert_eq!(lock.config.get().display.size, 32);
                ui.save(AfterSave::StayOpen);
                assert!(ui.page.get() == Page::Lock && lock.tab.get() == Tab::Display);
                assert!(ui.changed() && !lock.error.get().is_empty());
                assert_eq!(ui.shell.lock.saved.get().display, Display::default());
            }
            lock.change_size("16".into());
            assert!(!ui.changed() && lock.error.get().is_empty());
        });
    }

    #[test]
    fn resetting_style_leaves_general_and_password_drafts_untouched() {
        with_preview(|ui| {
            let lock = ui.lock;
            lock.config.update(|c| {
                c.hotkey = "Alt+K".into();
                c.display.text = "暂时离开".into();
                c.display.color = TextColor::Gold;
                c.display.style = TextStyle::BoldItalic;
            });
            lock.password.set(true);
            lock.change_size("48".into());
            lock.tab.set(Tab::Display);
            lock.restore_display();
            assert_eq!(lock.config.get().display, Display::default());
            assert_eq!(lock.size.get(), "16");
            assert_eq!(lock.config.get().hotkey, "Alt+K");
            assert!(lock.password.get() && ui.changed());
            ui.save(AfterSave::StayOpen);
            assert!(lock.tab.get() == Tab::General && !lock.error.get().is_empty());
        });
    }
}
