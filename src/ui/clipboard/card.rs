use super::*;
use chrono::Datelike;
use nsh_core::{ObjectPosition, PositionAxis, element::Memo};

impl Board {
    pub(super) fn card(self, item: Clip, index: ListPosition) -> impl IntoElement {
        let id = item.id;
        let initial = item.clone();
        let clip = computed(move || {
            self.history
                .with(|h| h.clip(id))
                .unwrap_or_else(|| initial.clone())
        });
        let row = Row {
            element: element_ref(),
            height: stored(px(0.)),
        };
        self.rows.with(|rows| {
            rows.insert(id, row);
        });
        nsh_core::element::cleanup(move || {
            self.rows.try_with(|rows| {
                if rows.get(&id).is_some_and(|r| r.element == row.element) {
                    rows.remove(&id);
                }
            });
        });
        let selected = move || self.history.with(|h| h.selected == Some(id));
        let accent = move || if selected() { ON_TINT } else { ACCENT };
        let hovered = signal(false);
        let timestamp = self.stamp(&item);
        let glyph = match item.content {
            Content::Photo(_) => icon!("image"),
            Content::File { .. } => icon!("file-text"),
            Content::Link => icon!("link"),
            _ => icon!("text"),
        };
        let tools = view()
            .flex_row()
            .flex_shrink_0()
            .mt(px(-3.0))
            .mr(px(-6.0))
            .children(
                [Action::Favorite, Action::Pin, Action::Remove]
                    .map(move |action| self.tool(clip, action)),
            );
        let body = view()
            .flex_row()
            .items_start()
            .gap(px(4.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(self.card_content(item)),
            )
            .child(tools);
        let footer = view()
            .flex_row()
            .h(px(17.0))
            .items_center()
            .gap(px(6.0))
            .text_color(MUTED)
            .child(
                text(move || format!("#{}", index.index() + 1))
                    .flex_1()
                    .text_color(accent)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                text(move || relative_time(self.now.get(), timestamp))
                    .tooltip(text(full_time(timestamp)))
                    .text_size(px(11.5)),
            )
            .child(svg(ImageSrc::svg_markup(glyph)).size(px(14.0)));

        view()
            .element_ref(&row.element)
            .on_layout(move |b: &Bounds<Points>| {
                row.height.replace(b.size.height);
            })
            .flex_shrink_0()
            .window_drag(false)
            .gap(px(7.0))
            .pt(px(10.0))
            .px(px(11.0))
            .pb(px(7.0))
            .rounded(RADIUS)
            .bg(move || if selected() { TINT } else { SURFACE })
            .border_1()
            .border_color(move || {
                if selected() {
                    ON_TINT.opacity(0.42)
                } else if hovered.get() {
                    LINE
                } else {
                    SURFACE
                }
            })
            .transition_colors()
            .duration(|| motion(150).as_millis() as f32)
            .on_mouse_enter(move |_: &MouseEvent| {
                hovered.set(true);
                self.hover_preview(id);
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                hovered.set(false);
                self.leave_card();
            })
            .on_press(move |e: &PressEvent| {
                self.stop_wheel();
                self.focus_list();
                if e.clicks == 2 {
                    self.confirm(id, e.modifiers.shift);
                } else {
                    self.history.update(|h| h.selected = Some(id));
                    if self.held.get() || self.preview.get_untracked().is_some() {
                        self.show_preview(id);
                    }
                }
            })
            .on_aux_click(move |e: &AuxClickEvent| {
                if e.button == AuxClickButton::Middle
                    && self.shell.clips.prefs.get_untracked().open_mouse == "middle"
                {
                    self.open_target(id);
                }
            })
            .on_context_menu(move |e: &ContextMenuEvent| {
                if self.shell.clips.prefs.get_untracked().open_mouse == "right"
                    && clip.with_untracked(|c| c.open_action().is_some())
                {
                    self.open_target(id);
                } else {
                    self.open_menu(Some(id), e.page_position)
                }
            })
            .child(body)
            .child(footer)
    }

    fn tool(self, clip: Memo<Clip>, action: Action) -> impl IntoElement {
        let id = clip.get_untracked().id;
        let source = match action {
            Action::Favorite => icon!("star"),
            Action::Pin => icon!("pin"),
            Action::Remove => icon!("trash-2"),
        };
        let active = move || {
            clip.with(|item| match action {
                Action::Favorite => item.favorite,
                Action::Pin => item.pinned,
                Action::Remove => false,
            })
        };
        button()
            .w(px(24.0))
            .h(px(25.0))
            .justify_center()
            .items_center()
            .rounded(RADIUS)
            .cursor_pointer()
            .accessibility_label(move || Some(action_label(action, &clip.get()).into()))
            .tooltip(text(move || action_label(action, &clip.get())))
            .selected(active)
            .text_color(move || {
                if !active() {
                    DIM
                } else if action == Action::Favorite {
                    GOLD
                } else if self.history.with(|h| h.selected == Some(id)) {
                    ON_TINT
                } else {
                    ACCENT
                }
            })
            .hover(move |s| {
                let s = s.bg(MUTED.opacity(0.12));
                if action == Action::Remove {
                    s.text_color(DANGER)
                } else {
                    s
                }
            })
            .transition_colors()
            .duration(|| motion(150).as_millis() as f32)
            .on_press(move || self.edit(id, action))
            .child(
                svg(move || {
                    if active() {
                        ImageSrc::svg_markup(
                            &source.replace("fill=\"none\"", "fill=\"currentColor\""),
                        )
                    } else {
                        ImageSrc::svg_markup(source)
                    }
                })
                .size(px(15.0))
                .rotate(deg(if action == Action::Pin { 36.0 } else { 0.0 })),
            )
    }

    pub(super) fn stamp(self, clip: &Clip) -> DateTime<Local> {
        clip.captured_ms
            .and_then(DateTime::from_timestamp_millis)
            .map(|t| t.with_timezone(&Local))
            .unwrap_or(self.start)
    }

    fn photo_card(self, id: usize, label: String) -> AnyElement {
        let image_view = move |url: String| {
            image(url)
                .label(label.clone())
                .w(px(222.0))
                .max_w_full()
                .h(px(103.0))
                .object_fit(ResizeMode::Cover)
                .object_position(ObjectPosition::new(
                    PositionAxis::CENTER,
                    PositionAxis::start(DefiniteLength::Fraction(Percentage(0.46))),
                ))
                .rounded(RADIUS)
        };
        let loaded = stored(None);
        let thumbnail = computed(move || {
            // A mounted row keeps its current image if the shared cache
            // evicts it. Recycling the cell drops this reference.
            if let Some(source) = loaded.get() {
                return Some(source);
            }
            let source = self.history.with(|h| h.thumbnail(id));
            loaded.replace(source.clone());
            source
        });
        if thumbnail.get_untracked().is_none() {
            after_render(move || {
                self.send(ClipCommand::Thumbnail(id));
            });
        }
        // Reserve the final size while the worker retrieves the thumbnail.
        view()
            .w(px(222.0))
            .max_w_full()
            .h(px(103.0))
            .rounded(RADIUS)
            .bg(CHROME)
            .child(dynamic(move || {
                thumbnail.get().map(|source| image_view(source.to_string()))
            }))
            .into_element()
    }

    fn card_content(self, clip: Clip) -> AnyElement {
        let text_size = px(14.0);
        let line_height = px(21.28);
        let accent = move || {
            if self.history.with(|h| h.selected == Some(clip.id)) {
                ON_TINT
            } else {
                ACCENT
            }
        };
        match clip.content {
            Content::Photo(_) => self.photo_card(clip.id, clip.text.to_string()),
            Content::File { details, .. } => {
                let logo = if clip.text.ends_with(".fig") {
                    svg(ImageSrc::svg_markup(include_str!(
                        "../../../prototypes/assets/apps/figma.svg"
                    )))
                    .w(px(26.0))
                    .h(px(30.0))
                } else {
                    svg(ImageSrc::svg_markup(if clip.text.ends_with(".zip") {
                        icon!("file-archive")
                    } else {
                        icon!("file-text")
                    }))
                    .size(px(29.0))
                    .text_color(accent)
                };
                view()
                    .flex_row()
                    .min_h(px(42.0))
                    .items_center()
                    .gap(px(10.0))
                    .child(logo.flex_shrink_0())
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                text(clip.text.to_string())
                                    .text_size(text_size)
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(line_height)
                                    .truncate(),
                            )
                            .child(
                                text(details.to_string())
                                    .text_color(MUTED)
                                    .text_size(px(12.0))
                                    .line_height(px(18.24))
                                    .truncate(),
                            ),
                    )
                    .into_element()
            }
            Content::Link => view()
                .flex_row()
                .min_h(px(23.0))
                .items_center()
                .gap(px(10.0))
                .text_color(accent)
                .child(
                    svg(ImageSrc::svg_markup(icon!("link")))
                        .size(px(16.0))
                        .flex_shrink_0(),
                )
                .child(
                    text(clip.text.to_string())
                        .text_size(text_size)
                        .flex_1()
                        .line_height(line_height)
                        .truncate(),
                )
                .into_element(),
            Content::Color(rgba) => view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(swatch(rgba))
                .child(
                    text(clip.text.to_string())
                        .text_size(text_size)
                        .flex_1()
                        .truncate(),
                )
                .into_element(),
            #[cfg(test)]
            Content::Code => text(clip.text.to_string())
                .text_size(px(13.0))
                .font_family("Cascadia Code, Consolas, monospace")
                .line_height(px(19.5))
                .into_element(),
            _ => text(move || {
                self.history
                    .with(|h| clip.summary(h.mask_sensitive).to_owned())
            })
            .text_size(text_size)
            .line_height(line_height)
            .number_of_lines(3)
            .into_element(),
        }
    }
}

pub(super) fn action_label(action: Action, clip: &Clip) -> &'static str {
    match action {
        Action::Favorite if clip.favorite => "取消收藏",
        Action::Favorite => "收藏",
        Action::Pin if clip.pinned => "取消置顶",
        Action::Pin => "置顶",
        Action::Remove => "删除",
    }
}

pub(super) fn full_time(stamp: DateTime<Local>) -> String {
    stamp.format("%Y/%-m/%-d %H:%M:%S").to_string()
}

fn relative_time(now: DateTime<Local>, stamp: DateTime<Local>) -> String {
    let minutes = now.signed_duration_since(stamp).num_minutes();
    if minutes <= 0 {
        return "刚刚".into();
    }
    if minutes < 60 {
        return format!("{minutes} 分钟前");
    }
    let today = now.date_naive();
    if stamp.date_naive() == today {
        return format!("{} 小时前", minutes / 60);
    }
    if Some(stamp.date_naive()) == today.pred_opt() {
        return stamp.format("昨天 %H:%M").to_string();
    }
    if now.year() == stamp.year() {
        stamp.format("%m-%d").to_string()
    } else {
        stamp.format("%Y-%m-%d").to_string()
    }
}

fn swatch(rgba: u32) -> AnyElement {
    let rgb = rgba >> 8;
    let alpha = (rgba & 0xff) as u8;
    let color = AdaptiveColor::rgb(rgb, rgb);
    let sample = view()
        .size(px(24.0))
        .flex_shrink_0()
        .rounded(RADIUS)
        .overflow_hidden();
    if alpha == 255 {
        return sample.bg(color).into_element();
    }
    sample
        .children((0..4).map(|row| {
            view().flex_row().children((0..4).map(move |col| {
                view()
                    .size(px(6.))
                    .bg(if (row + col) % 2 == 0 { LINE } else { SURFACE })
            }))
        }))
        .child(
            view()
                .absolute()
                .inset(px(0.))
                .bg(color.opacity(f32::from(alpha) / 255.)),
        )
        .into_element()
}

pub(super) fn image_source(photo: Photo) -> String {
    match photo {
        Photo::Recorded { source, .. } => source.to_string(),
        #[cfg(test)]
        Photo::Sample { jpeg, .. } => {
            use base64::prelude::*;
            format!("data:image/jpeg;base64,{}", BASE64_STANDARD.encode(jpeg))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, TimeZone};
    #[test]
    fn local_days_and_years_across_midnight() {
        let date = |y, m, d, h, min| Local.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap();
        let now = date(2026, 1, 1, 0, 40);
        for (stamp, label) in [
            (now + TimeDelta::minutes(1), "刚刚"),
            (now - TimeDelta::seconds(59), "刚刚"),
            (date(2025, 12, 31, 23, 41), "59 分钟前"),
            (date(2025, 12, 31, 23, 40), "昨天 23:40"),
            (date(2025, 12, 30, 12, 1), "2025-12-30"),
        ] {
            assert_eq!(relative_time(now, stamp), label);
        }
        let now = date(2026, 3, 1, 8, 45);
        assert_eq!(relative_time(now, date(2026, 3, 1, 6, 45)), "2 小时前");
        assert_eq!(relative_time(now, date(2026, 2, 28, 7, 12)), "昨天 07:12");
        assert_eq!(relative_time(now, date(2026, 2, 27, 7, 12)), "02-27");
    }
}
