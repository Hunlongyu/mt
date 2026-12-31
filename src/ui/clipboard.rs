//! Clipboard panel. The same keyed list is kept while the footer switches
//! between filters and search, so restoring a query never recreates the window.
use super::*;
use crate::history::{Action, Clip, Content, Filter, History, Photo};
use crate::platform::windows::launcher_resize;
use chrono::{DateTime, Local};
use nsh_core::element::{ListLayout, Position as ListPosition, ViewableItems, input, list};
use nsh_core::{LayoutAnimation, LayoutCurve, LayoutTransition, element::after_render};
use std::{collections::HashMap, time::Instant};

use crate::clips::Command as ClipCommand;
mod live;
pub(crate) use live::Controller;
mod actions;
mod card;
mod menu;
mod preview;
mod wheel;

const LIST_INSET: Points = px(6.0);

#[derive(Clone, Copy)]
struct Row {
    element: ElementRef,
    height: Stored<Points>,
}

#[derive(Clone, Copy)]
struct Board {
    shell: Shell,
    history: Signal<History>,
    root: ElementRef,
    input: ElementRef,
    list: ElementRef,
    rows: Stored<HashMap<usize, Row>>,
    glide: Stored<Option<wheel::Flight>>,
    wheel_position: Stored<Option<Point<Points>>>,
    offset: Stored<f32>,
    viewable: Stored<Option<(usize, usize)>>,
    anchor: Stored<Option<(usize, Points)>>,
    search_anchor: Stored<Option<(usize, Points)>>,
    owner: Owner,
    viewport: Signal<Size<Points>>,
    menu: Signal<Option<menu::Popup>>,
    menu_focus: Signal<usize>,
    help: Signal<bool>,
    preview: Signal<Option<preview::Preview>>,
    preview_body: ElementRef,
    preview_offset: Stored<f32>,
    pending: Stored<Option<Spawned<()>>>,
    held: Stored<bool>,
    preview_token: Stored<u64>,
    requested_preview: Stored<Option<usize>>,
    writing: Stored<bool>,
    restore_scroll: Stored<Option<f32>>,
    return_target: Stored<Option<crate::platform::windows::Foreground>>,
    start: DateTime<Local>,
    now: Signal<DateTime<Local>>,
}

impl Shell {
    pub(super) fn remember_clipboard_size(self, change: launcher_resize::SizeChange) {
        let mut size = self.clipboard_size.get();
        if let Some(width) = change.width {
            size.width = px(f32::from(width));
        }
        if let Some(height) = change.height {
            size.height = px(f32::from(height));
        }
        self.clipboard_size.replace(size);
    }
}

pub(super) fn panel(shell: Shell) -> impl IntoElement {
    let (sender, mut resized) = tokio::sync::mpsc::unbounded_channel();
    drop(run_on_main_thread(move || {
        launcher_resize::listen_clipboard(sender)
    }));
    drop(spawn(async move {
        while let Some(change) = resized.recv().await {
            shell.remember_clipboard_size(change);
        }
    }));
    let board = Board {
        shell,
        history: signal(History::empty()),
        root: element_ref(),
        input: element_ref(),
        list: element_ref(),
        rows: stored(HashMap::new()),
        preview_token: stored(0),
        requested_preview: stored(None),
        writing: stored(false),
        restore_scroll: stored(None),
        glide: stored(None),
        wheel_position: stored(None),
        offset: stored(0.0),
        viewable: stored(None),
        anchor: stored(None),
        search_anchor: stored(None),
        owner: Owner::current(),
        viewport: signal(size(px(344.0), px(HEIGHT))),
        menu: signal(None),
        menu_focus: signal(0),
        help: signal(false),
        preview: signal(None),
        preview_body: element_ref(),
        preview_offset: stored(0.0),
        pending: stored(None),
        held: stored(false),
        return_target: stored(None),
        start: Local::now(),
        now: signal(Local::now()),
    };
    board.bind_keys();
    board.observe_window();
    board.connect();
    after_render(move || board.focus_list());
    drop(spawn(async move {
        loop {
            timer(Duration::from_secs(60)).await;
            if untracked(|| board.interactive() || shell.previewing(Panel::Clipboard)) {
                board.now.set(Local::now());
            }
        }
    }));

    view()
        .flex_1()
        .bg(CHROME)
        .element_ref(&board.root)
        // Also suppress NSH's pointer-driven focus inside the window.
        .focusable(move || !shell.settings.get() && shell.browsing.get().is_none())
        .on_mouse_up(move |_: &MouseEvent| shell.launcher_search.set(false))
        .on_aux_click(move |e: &AuxClickEvent| board.side_scroll(e))
        .on_key_up(move |event: &KeyEvent| {
            if board.held.get() && event.key.as_str() == " " {
                board.clear_preview();
            }
        })
        .on_layout(move |b: &Bounds<Points>| board.viewport.set(b.size))
        .on_context_menu(move |e: &ContextMenuEvent| board.open_menu(None, e.page_position))
        // Keep the top inset outside the scrolling viewport.
        .child(view().h(LIST_INSET).flex_shrink_0().window_drag(true))
        .child(board.list())
        .child(board.footer())
        .child(board.popup())
        .child(when(board.help, move || board.help_content()))
        .child(board.preview_window())
}

impl Board {
    fn interactive(self) -> bool {
        self.shell.clipboard.get() && !self.shell.settings.get()
    }

    fn focus_list(self) {
        if untracked(|| self.interactive()) && self.shell.browsing.get_untracked().is_none() {
            self.root.focus_in_place();
        }
    }

    fn observe_window(self) {
        let window = desktop::current_window();
        let has_focus = computed(move || window.state().is_some_and(|s| s.focused));
        effect(move || {
            let visible = self.interactive();
            let side = self.shell.previewing(Panel::Clipboard);
            let focused = has_focus.get();
            let browsing = self.shell.browsing.get().is_some();
            let blocked = self.shell.settings.get() || self.shell.editing.get();
            untracked(|| {
                if !visible || (!focused && !browsing) || blocked {
                    self.stop_wheel();
                    self.clear_preview();
                    self.menu.set(None);
                }
                if visible || side {
                    self.now.set(Local::now());
                }
                if !visible {
                    self.help.set(false);
                    self.return_target.replace(None);
                    self.end_search();
                } else if focused && !self.history.with(History::searching) {
                    self.focus_list();
                }
            });
        });
    }

    fn selected(self) -> Option<usize> {
        self.history.with_untracked(|h| h.selected)
    }

    fn reveal_selected(self) {
        self.stop_wheel();
        self.leave_card();
        after_render(move || {
            let Some((id, index)) = self
                .history
                .with_untracked(|h| Some((h.selected?, h.selected_index()?)))
            else {
                return;
            };
            // A distant record has no mounted element to reveal. An edge
            // row can be only partly visible, so align that edge explicitly.
            let align = match self.viewable.get() {
                Some((first, last)) if index > first && index < last => None,
                Some((_, last)) if index >= last && index > 0 => Some(1.0),
                _ => Some(0.0),
            };
            if let Some(edge) = align {
                self.list
                    .scroll_to_index(index as u32, Percentage(edge), px(0.), false);
            }
            if self.held.get()
                || self.preview.get_untracked().is_some()
                || self.requested_preview.get().is_some()
            {
                self.show_preview(id);
            }
        });
    }

    fn scroll_to(self, y: f32) {
        self.stop_wheel();
        self.anchor.replace(None);
        let restore = if self.history.with_untracked(History::searching) {
            None
        } else {
            self.search_anchor.replace(None)
        };
        after_render(move || {
            // Estimated heights change while the list is measured. Restore a
            // record and its pixel offset in preference to a stale total.
            if let Some((id, offset)) = restore
                && let Some(i) = self.history.with_untracked(|h| h.index(id))
            {
                self.list
                    .scroll_to_index(i as u32, Percentage(0.), -offset, false);
            } else {
                self.list.scroll_to_offset(px(y), false);
            }
        });
    }

    fn scrolled(self, offset: f32) {
        self.offset.replace(offset);
        let position = self.list.measure_scroll_position();
        drop(spawn(async move {
            let Some(at) = position.await else {
                return;
            };
            if self.offset.get() != offset {
                return;
            }
            // NSH cells have local coordinates. Only walk the part between
            // the first visible item and a stationary pointer, never history.
            let hovered = self.history.with_untracked(|h| {
                let visible = h.visible();
                let start = at.index as usize;
                self.anchor
                    .replace(visible.get(start).map(|item| (item.id, at.offset)));
                // One wheel turn can move several rows past a still pointer.
                let pos = if self.glide.with(|flight| flight.is_some()) {
                    self.wheel_position.get()
                } else {
                    self.wheel_position.replace(None)
                }?;
                if self.held.get()
                    || (self.preview.with_untracked(Option::is_none)
                        && self.requested_preview.get().is_none())
                    || pos.x < LIST_INSET
                    || pos.x > self.viewport.get_untracked().width - LIST_INSET
                {
                    return None;
                }
                let mut y = pos.y - LIST_INSET + at.offset;
                self.rows.with(|rows| {
                    for item in visible.get(start..)? {
                        let height = rows.get(&item.id)?.height.get();
                        if y < height {
                            return (y >= px(0.)).then_some(item.id);
                        }
                        y -= height + LIST_INSET;
                    }
                    None
                })
            });
            if let Some(id) = hovered {
                self.show_preview(id);
            }
        }));
    }

    fn list(self) -> impl IntoElement {
        list(
            move || self.history.with(|h| h.visible().len()),
            move |at| {
                // NSH recycles cells. Rebind a card only when the record itself
                // changes; selection, flags, clocks and thumbnails update in place.
                let identity = computed(move || {
                    let i = at.index();
                    self.history.with(|h| {
                        h.visible()
                            .get(i)
                            .map(|c| (c.id, c.captured_ms, matches!(c.content, Content::Sensitive)))
                    })
                });
                // A wheel listener on the list itself only observes native
                // scrolling. Take the event inside the cell (including gaps)
                // so Ctrl+wheel can move the preview without moving history.
                view()
                    .px(LIST_INSET)
                    .pb(LIST_INSET)
                    .on_wheel(move |e: &WheelEvent| self.wheel(e))
                    .child(dynamic(move || {
                        let (id, _, _) = identity.get()?;
                        let item = self.history.with_untracked(|h| h.clip(id))?;
                        Some(self.card(item, at))
                    }))
            },
        )
        .key_at(move |i| self.history.with(|h| h.visible().get(i).map(|c| c.id)))
        .estimated_item_size(px(86.0))
        .flex_1()
        .element_ref(&self.list)
        .scrollbar(false)
        .window_drag(true)
        .empty(
            text(move || self.history.with(History::empty_label))
                .text_color(MUTED)
                .text_size(px(13.0))
                .py(px(32.0))
                .text_center(),
        )
        .on_viewable_items_change(move |e: &ViewableItems| {
            self.viewable.replace(e.viewable);
        })
        .on_scroll(move |e: &ScrollEvent| self.scrolled(e.offset.y.0))
        .on_mouse_move(move |e: &MouseEvent| {
            if self.wheel_position.get().is_some() {
                self.wheel_position.replace(Some(e.page_position));
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            self.wheel_position.replace(None);
            if !self.held.get() {
                self.clear_preview();
            }
        })
    }

    fn footer(self) -> impl IntoElement {
        let searching = computed(move || self.history.with(History::searching));
        view()
            .flex_row()
            .h(px(TAB_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .bg(SURFACE)
            .border_t(px(1.0))
            .border_color(LINE)
            .child(when(move || !searching.get(), move || self.tabs()))
            .child(when(searching, move || self.search_bar()))
    }

    fn tabs(self) -> impl IntoElement {
        let width = signal(344.0_f32);
        let last_wheel = stored(None::<Instant>);
        let tabs = view()
            .flex_row()
            .flex_1()
            .h_full()
            .gap(px(4.0))
            .px(px(8.0))
            .on_layout(move |b: &Bounds<Points>| width.set(b.size.width.0))
            .on_wheel(move |e: &WheelEvent| {
                let delta = e.delta.xy().1;
                if e.modifiers.ctrl
                    || delta == 0.0
                    || last_wheel
                        .get()
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(115))
                {
                    return;
                }
                last_wheel.replace(Some(Instant::now()));
                self.cycle(delta > 0.0);
            })
            .children(Filter::TABS.map(move |filter| {
                let selected = move || self.history.with(|h| h.filter == filter);
                button()
                    .flex_1()
                    .max_w(px(130.0))
                    .items_center()
                    .justify_center()
                    .selected(selected)
                    .cursor_pointer()
                    .text_color(MUTED)
                    .hover(|s| s.text_color(INK))
                    .on_press(move || self.filter(if selected() { Filter::All } else { filter }))
                    .child(dynamic(move || {
                        let label = text(filter.label()).text_size(px(13.0));
                        if selected() {
                            label.text_color(ACCENT).font_weight(FontWeight::SEMIBOLD)
                        } else {
                            label
                        }
                    }))
            }))
            .child(indicator(
                move || {
                    let current = self.history.with(|h| h.filter);
                    let i = Filter::TABS.iter().position(|f| *f == current)? as f32;
                    let tab = ((width.get() - 28.0) / 4.0).min(130.0);
                    Some(8.0 + (tab + 4.0) * i + tab / 2.0)
                },
                || motion(205).as_millis() as f32,
            ));
        view()
            .flex_row()
            .flex_1()
            .h_full()
            .items_center()
            .child(tabs)
            .child(when(
                move || self.display_paused(),
                move || {
                    button()
                        .size(px(32.0))
                        .mr(px(4.0))
                        .rounded(RADIUS)
                        .items_center()
                        .justify_center()
                        .text_color(ACCENT)
                        .accessibility_label(Some("恢复记录".into()))
                        .tooltip(text("恢复记录"))
                        .cursor_pointer()
                        .hover(|s| s.bg(HOVER))
                        .on_press(move || {
                            if untracked(|| self.interactive()) {
                                self.shell.clips.pause(self.shell, false);
                            }
                        })
                        .child(svg(ImageSrc::svg_markup(icon!("play"))).size(px(16.0)))
                },
            ))
    }

    fn search_bar(self) -> impl IntoElement {
        let entrance = nsh_core::element::motion().entering(reveal());
        let query = computed(move || self.history.with(|h| h.query().to_owned()));
        view()
            .flex_1()
            .flex_row()
            .items_center()
            .pl(px(4.0))
            .pr(px(10.0))
            .gap_1()
            .bind_motion(&entrance)
            .child(
                button()
                    .size(px(32.0))
                    .rounded(RADIUS)
                    .items_center()
                    .justify_center()
                    .text_color(MUTED)
                    .accessibility_label(Some("退出搜索".into()))
                    .tooltip(text("退出搜索"))
                    .cursor_pointer()
                    .hover(|s| s.bg(HOVER))
                    .on_press(move || self.end_search())
                    .child(svg(ImageSrc::svg_markup(icon!("arrow-left"))).size(px(18.0))),
            )
            .child(
                input()
                    .element_ref(&self.input)
                    .flex_1()
                    .min_w(px(0.0))
                    .pl(px(2.0))
                    .h(px(28.0))
                    .placeholder("搜索历史内容")
                    .text_size(px(14.0))
                    .value(query)
                    .on_change(move |value: &str| self.set_query(value)),
            )
            .child(when(
                move || query.with(|s| !s.is_empty()),
                move || {
                    button()
                        .size(px(20.0))
                        .rounded(RADIUS)
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(HOVER))
                        .accessibility_label(Some("清空搜索".into()))
                        .on_press(move || {
                            if untracked(|| self.interactive()) {
                                self.set_query("");
                                self.input.focus_in_place();
                            }
                        })
                        .child(
                            svg(ImageSrc::svg_markup(icon!("x")))
                                .size(px(14.0))
                                .text_color(INK),
                        )
                },
            ))
    }

    fn set_query(self, value: &str) {
        self.clear_preview();
        self.history.update(|h| h.set_query(value));
        self.scroll_to(0.0);
    }

    fn start_search(self) {
        if !untracked(|| self.interactive()) {
            return;
        }
        self.stop_wheel();
        self.clear_preview();
        if self.history.with_untracked(History::searching) {
            self.input.focus();
            self.input.select_all();
        } else {
            if let Some(target) = self.shell.browsing.get_untracked() {
                self.return_target.replace(Some(target));
                self.shell.show(Panel::Clipboard);
            }
            self.search_anchor.replace(self.anchor.get());
            let offset = self.offset.get();
            self.history.update(|h| h.start_search(offset));
            self.scroll_to(0.0);
            self.owner.run(|| {
                after_render(move || {
                    if untracked(|| self.interactive())
                        && self.history.with_untracked(History::searching)
                    {
                        self.input.focus();
                    }
                })
            });
        }
    }

    fn end_search(self) {
        if !self.history.with_untracked(History::searching) {
            return;
        }
        self.stop_wheel();
        self.clear_preview();
        let mut offset = None;
        self.history.update(|h| offset = h.end_search());
        self.restore_scroll.replace(offset);
        let target = self.return_target.replace(None);
        if untracked(|| self.interactive()) {
            if let Some(target) = target
                && target.request_resume()
            {
                self.shell.browsing.set(Some(target));
            } else {
                self.focus_list();
            }
        }
    }

    fn cycle(self, forward: bool) {
        self.filter(self.history.with_untracked(|h| h.filter.cycle(forward)));
    }

    fn filter(self, filter: Filter) {
        self.clear_preview();
        animate_rows(165);
        self.history.update(|h| h.set_filter(filter));
        self.scroll_to(0.0);
        self.focus_list();
    }
}

fn animate_rows(ms: u64) {
    let duration = motion(ms);
    if !duration.is_zero() {
        animate_layout(LayoutAnimation::all(LayoutTransition::new(
            LayoutCurve::bezier(0.18, 0.8, 0.25, 1.0),
            duration.as_millis() as f32,
        )));
    }
}
