use super::*;
use crate::platform::windows::{Location, fit_to_pixels, mouse_anchor};
use icons::Inspection;
use model::search::Hit;
use nsh_core::element::{ListLayout, ViewableItems, list};

const BAR: f32 = 48.0;
const ROW: f32 = 39.0;
const ISSUE_ROW: f32 = 52.0;
const EMPTY_RESULTS: f32 = 83.0;
const MAX_RESULTS: f32 = 302.0;
const GAP: f32 = 8.0;

#[derive(Clone, Copy)]
enum Action {
    Launch,
    Locate,
    Edit,
}

fn result_action(key: &str, inspecting: bool) -> Action {
    match key {
        "f2" => Action::Edit,
        "enter" if !inspecting => Action::Launch,
        _ => Action::Locate,
    }
}

impl Launcher {
    pub(super) fn open_search(self, text: &str) {
        self.show_results(text, false);
    }

    pub(super) fn inspect_items(self) {
        self.show_results("", true);
    }

    fn show_results(self, text: &str, inspecting: bool) {
        self.cancel_drag();
        self.menu.set(None);
        self.inspecting.set(inspecting);
        if self.shell.launcher_search.get_untracked() && !text.is_empty() {
            // More keys may arrive at the launcher before Windows activates
            // the newly created search panel.
            self.query.update(|value| value.push_str(text));
        } else {
            self.query.set(text.into());
        }
        self.shell.launcher_search.set(true);
        if let Some(window) = self.search_window.get_untracked() {
            window.focus();
        }
    }

    pub(super) fn close_search(self) {
        self.shell.launcher_search.set(false);
    }

    fn back(self) {
        self.close_search();
        self.keyboard.set(true);
        self.shell.show(Panel::Launcher);
    }

    fn highlight_slot(self, slot: Slot) {
        // Land immediately, even when typing interrupts a tab transition.
        self.tab_motion.settle();
        if self.catalog.with_untracked(|c| c.current != slot.group) {
            self.shell.launcher_data.switch_category(slot.group);
        }
        self.choose(slot.index, true);
    }

    fn follow_result(self, hit: Option<Hit>) {
        if !self.shell.launcher_search.get_untracked() || self.inspecting.get_untracked() {
            return;
        }
        batch(|| {
            if let Some(hit) =
                hit.filter(|h| self.catalog.with_untracked(|c| h.resolve(c).is_some()))
            {
                self.highlight_slot(hit.slot);
            } else {
                self.keyboard.set(false);
                self.hovered_tile.set(None);
            }
        });
    }

    fn use_result(self, hit: Hit, action: Action) {
        if !self.shell.launcher_search.get_untracked() {
            return;
        }
        if matches!(action, Action::Launch) {
            if !self.inspecting.get_untracked()
                && let Some(item) = self
                    .catalog
                    .with_untracked(|c| hit.resolve(c).map(|(item, _)| item.clone()))
            {
                self.launch(item);
            }
            return;
        }
        if !self.catalog.with_untracked(|c| hit.resolve(c).is_some()) {
            return;
        }
        batch(|| {
            self.close_search();
            // On small displays the search window can cover the grid. Match
            // its stationary pointer before Windows replays the mouse move.
            if let Some(panel) = self.shell.window(Panel::Launcher).and_then(|w| w.state())
                && let Some(Location::Mouse(at)) = mouse_anchor().map(|a| a.target)
            {
                self.track_hover(point(at.x - panel.bounds.left(), at.y - panel.bounds.top()));
            }
            self.highlight_slot(hit.slot);
            if matches!(action, Action::Edit) {
                self.edit(editor::Form::Item(Some(hit.slot.index)));
            } else {
                self.shell.show(Panel::Launcher);
            }
        });
    }

    pub(super) fn escape_search(self) {
        if self.query.with_untracked(String::is_empty) {
            self.back();
        } else {
            self.query.set(String::new());
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Placement {
    rect: Bounds<Points>,
    above: bool,
}

// Choose a side using the space for the bar and empty message (about two rows).
// The number of matches can then change the list height, never the input anchor.
fn placement(panel: Bounds<Points>, area: Bounds<Points>, results: f32, scale: f32) -> Placement {
    let width = panel
        .size
        .width
        .0
        .clamp(300.0, 404.0)
        .min((area.size.width.0 - 2.0 * GAP).max(1.0));
    let top = area.top().0 + GAP;
    let bottom = area.bottom().0 - GAP;
    let min_height = BAR + EMPTY_RESULTS;
    let mut height = BAR + results.min(MAX_RESULTS).min(area.size.height.0 * 0.5);
    let mut x = panel.left().0;
    let mut y = panel.top().0;
    let anchor = panel.top().0 - GAP;
    let above = anchor - top >= min_height;
    if above {
        // Windows rounds position and size independently. Snap the height
        // first so a fractional DPI cannot shift the bottom by one pixel.
        height = (height.min(anchor - top) * scale).round() / scale;
        y = anchor - height;
    } else {
        if panel.right().0 + GAP + width <= area.right().0 - GAP {
            x = panel.right().0 + GAP;
        } else if panel.bottom().0 + GAP + min_height <= bottom {
            y = panel.bottom().0 + GAP;
        } else if panel.left().0 - GAP - width >= area.left().0 + GAP {
            x = panel.left().0 - GAP - width;
        } else {
            y = anchor - BAR;
        }
        y = y.min(bottom - min_height).max(top);
        height = height.min(bottom - y).max(1.0);
    }
    x = x.min(area.right().0 - width - GAP).max(area.left().0 + GAP);
    Placement {
        rect: fit_to_pixels(
            Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
            area,
            scale,
        ),
        above,
    }
}

fn bounds(ui: Launcher, result_height: f32) -> Option<(nsh_core::desktop::DisplayId, Placement)> {
    let state = ui.shell.window(Panel::Launcher)?.state()?;
    let screen = displays::for_window(state)?;
    Some((
        screen.id,
        placement(
            state.bounds,
            screen.visible_bounds,
            result_height,
            screen.scale_factor,
        ),
    ))
}

pub(super) fn window(ui: Launcher) -> impl IntoElement {
    // Clicking the sibling panel or opening settings can close this window
    // without a native close request. Clear type-ahead and its stale handle.
    effect(move || {
        if !ui.shell.launcher_search.get() {
            ui.query.set(String::new());
            ui.inspecting.set(false);
            ui.icons.search.set(Vec::new());
            ui.search_window.set(None);
        }
    });
    when(ui.shell.launcher_search, move || search_window(ui))
}

fn search_window(ui: Launcher) -> impl IntoElement {
    let mut attrs = frameless();
    attrs.resizable = Some(false);
    attrs.close_on_escape = Some(false);
    attrs.activate = Some(true);
    attrs.close_on_blur = Some(false);
    let mut window = desktop::window();
    if let Some((id, layout)) = untracked(|| bounds(ui, 0.0)) {
        window = window
            .display(id)
            .default_position(WindowPosition::At(layout.rect.origin))
            .default_size(layout.rect.size);
    } else {
        window = window
            .default_position(WindowPosition::ParentCenter)
            .default_size(size(px(320.0), px(BAR)));
    }
    window
        .id("launcher-search")
        .title("搜索启动项 - MT")
        .kind(WindowKind::Panel)
        .parent("launcher")
        .attributes(attrs)
        .on_open_change(move |e| {
            if !e.open {
                ui.close_search();
            }
        })
        .content(move || content(ui))
}

fn content(ui: Launcher) -> impl IntoElement {
    install_chrome();
    let win = desktop::current_window();
    ui.search_window.set(Some(win.clone()));
    let results = computed(move || {
        if ui.inspecting.get() {
            ui.icons.inspection.with(|state| match state {
                Inspection::Done(issues) => issues.iter().map(|(hit, _)| *hit).collect(),
                _ => Vec::new(),
            })
        } else {
            ui.query
                .with(|text| ui.catalog.with(|catalog| catalog.find(text)))
        }
    });
    let selected = signal(0usize);
    // Only typing and keyboard navigation move the grid. Mouse hover changes
    // the row alone. Do not subscribe the query reset to category changes.
    let select = move |index| {
        selected.set(index);
        ui.follow_result(results.with_untracked(|hits| hits.get(index).copied()));
    };
    let list_ref = element_ref();
    let viewable = signal(ViewableItems::default());
    let row = move || if ui.inspecting.get() { ISSUE_ROW } else { ROW };
    effect(move || {
        ui.query.get();
        ui.inspecting.get();
        select(0);
        // A new query starts at the top. NSH only reports a changed range.
        if viewable
            .get_untracked()
            .viewable
            .is_some_and(|(first, _)| first > 0)
        {
            viewable.set(ViewableItems::default());
        }
        list_ref.scroll_to_offset(px(0.0), false);
    });
    effect(move || {
        if !ui.shell.launcher_search.get() || ui.inspecting.get() {
            ui.icons.search.set(Vec::new());
            return;
        }
        ui.icons
            .search
            .set(results.with(|hits| visible_hits(hits, viewable.get())));
    });
    let desired = computed(move || {
        let count = results.with(Vec::len);
        let height = if count == 0
            && (ui.inspecting.get() || ui.query.with(|text| !text.trim().is_empty()))
        {
            EMPTY_RESULTS
        } else {
            count as f32 * row()
        };
        bounds(ui, height)
    });
    effect(move || {
        if let Some((_, layout)) = desired.get() {
            win.set_bounds(displays::frame(layout.rect));
        }
    });
    for key in [
        "escape",
        "up",
        "down",
        "enter",
        "ctrl+enter",
        "f2",
        "ctrl+f",
    ] {
        on_key_with(
            key,
            KeyOptions {
                when: When::Always,
                over_focused: OverFocused::Always,
                repeat: matches!(key, "up" | "down"),
                ..Default::default()
            },
            move |_| {
                let i = selected.get_untracked();
                match key {
                    "escape" => ui.escape_search(),
                    "ctrl+f" => ui.open_search(""),
                    "enter" | "ctrl+enter" | "f2" => {
                        if let Some(hit) = results.with_untracked(|r| r.get(i).copied()) {
                            ui.use_result(hit, result_action(key, ui.inspecting.get_untracked()));
                        }
                    }
                    _ => {
                        let Some(end) = results.with_untracked(|r| r.len().checked_sub(1)) else {
                            return;
                        };
                        let index = if key == "up" {
                            i.saturating_sub(1).min(end)
                        } else {
                            (i + 1).min(end)
                        };
                        select(index);
                        if let Some(edge) = reveal_edge(index, viewable.get_untracked().viewable) {
                            list_ref.scroll_to_index(
                                index as u32,
                                Percentage(edge),
                                px(0.0),
                                false,
                            );
                        }
                    }
                }
            },
        );
    }
    let field = element_ref();
    // Handle type-ahead between the window gaining focus and the input
    // becoming the focused editor. Once focused, the native field owns IME.
    on_key_char(KeyOptions::default(), move |s| {
        ui.inspecting.set(false);
        ui.query.update(|value| value.push_str(s));
        field.focus();
    });
    let entrance = nsh_core::element::motion().entering(reveal());
    view()
        .flex_1()
        .style_when(
            move || !ui.inspecting.get() && desired.get().is_some_and(|(_, layout)| layout.above),
            |s| s.flex_col_reverse(),
        )
        .bg(SURFACE)
        .text_color(INK)
        .font_family(FONT)
        .text_size(px(14.0))
        .p(px(5.0))
        .bind_motion(&entrance)
        .child(
            view()
                .flex_row()
                .items_center()
                .h(px(38.0))
                .flex_shrink_0()
                .gap(px(8.0))
                .px(px(7.0))
                .child(
                    button()
                        .size(px(32.0))
                        .cursor_pointer()
                        .rounded(RADIUS)
                        .items_center()
                        .justify_center()
                        .accessibility_label(Some("关闭搜索".into()))
                        .hover(|s| s.bg(HOVER))
                        .on_press(move || ui.back())
                        .child(glyph(icon!("arrow-left"), 18.0, MUTED)),
                )
                .child(dynamic(move || {
                    if ui.inspecting.get() {
                        return text(move || {
                            ui.icons.inspection.with(|state| match state {
                                Inspection::Done(issues) => {
                                    format!("失效启动项（{}）", issues.len())
                                }
                                _ => "检查失效项".to_owned(),
                            })
                        })
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .into_element();
                    }
                    focus_on_open(field);
                    input()
                        .element_ref(&field)
                        .h(px(32.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .value(ui.query)
                        .auto_focus(true)
                        .placeholder("搜索所有分类")
                        .on_change(move |s: &str| ui.query.set(s.to_owned()))
                        .into_element()
                }))
                .child(when(
                    move || ui.inspecting.get(),
                    || {
                        text("回车定位 · F2 编辑")
                            .text_size(px(12.0))
                            .text_color(MUTED)
                    },
                ))
                .child(when(
                    move || ui.query.with(|s| !s.is_empty()),
                    move || {
                        button()
                            .size(px(22.0))
                            .rounded(RADIUS)
                            .items_center()
                            .justify_center()
                            .accessibility_label(Some("清空搜索".into()))
                            .cursor_pointer()
                            .hover(|s| s.bg(HOVER))
                            .on_press(move || {
                                ui.query.set(String::new());
                                field.focus_in_place();
                            })
                            .child(glyph(icon!("x"), 14.0, MUTED))
                    },
                )),
        )
        .child(
            list(
                move || results.with(Vec::len),
                move |at| {
                    dynamic(move || {
                        let i = at.index();
                        let (hit, issue) = if ui.inspecting.get() {
                            let (hit, reason) = ui.icons.inspection.with(|state| match state {
                                Inspection::Done(issues) => issues.get(i).cloned(),
                                _ => None,
                            })?;
                            (hit, Some(reason))
                        } else {
                            (results.with(|hits| hits.get(i).copied())?, None)
                        };
                        ui.catalog.with(|c| {
                            let (item, group) = hit.resolve(c)?;
                            Some(result_view(ui, selected, i, hit, item, group, issue))
                        })
                    })
                },
            )
            .key_at(move |i| results.with(|hits| hits.get(i).map(|hit| hit.version)))
            .smooth_wheel(true)
            .estimated_item_size(move || px(row()))
            .flex_1()
            .element_ref(&list_ref)
            .on_viewable_items_change(move |e: &ViewableItems| viewable.set(*e))
            .empty(
                view()
                    .h(px(EMPTY_RESULTS))
                    .items_center()
                    .justify_center()
                    .child(
                        text(move || {
                            if ui.inspecting.get() {
                                ui.icons.inspection.with(|state| match state {
                                    Inspection::Pending => "正在检查启动项…",
                                    Inspection::Failed => "检查失败，请重试",
                                    Inspection::Done(_) => "未发现失效启动项",
                                })
                            } else {
                                "没有匹配的启动项"
                            }
                        })
                        .text_size(px(13.0))
                        .text_color(MUTED),
                    ),
            ),
        )
}

// NSH's list reports both partially and fully visible rows. Align only
// the edge being reached and leave the viewport still for interior rows.
fn reveal_edge(index: usize, visible: Option<(usize, usize)>) -> Option<f32> {
    match visible {
        Some((first, last)) if first < index && index < last => None,
        Some((_, last)) if index >= last && index > 0 => Some(1.0),
        _ => Some(0.0),
    }
}

fn visible_hits(hits: &[Hit], view: ViewableItems) -> Vec<Hit> {
    view.indices()
        .filter_map(|i| hits.get(i).copied())
        .collect()
}

fn result_view(
    ui: Launcher,
    selected: Signal<usize>,
    i: usize,
    hit: Hit,
    app: &Item,
    group: &str,
    issue: Option<String>,
) -> View {
    let height = if issue.is_some() { ISSUE_ROW } else { ROW };
    let row = view()
        .h(px(height))
        .flex_shrink_0()
        .rounded(RADIUS)
        .flex_row()
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .bg(move || if selected.get() == i { HOVER } else { SURFACE })
        .on_mouse_move(move |_: &MouseEvent| selected.set(i));
    let main = button()
        .flex_1()
        .min_w(px(0.0))
        .h(px(height))
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .cursor_pointer();
    let label = text(app.title.clone()).truncate().text_size(px(13.0));
    let group = text(group.to_owned())
        .max_w(px(88.0))
        .truncate()
        .text_size(px(11.0))
        .text_color(MUTED);
    let secondary = |label: &'static str, hint, icon, action| {
        button()
            .size(px(32.0))
            .flex_shrink_0()
            .cursor_pointer()
            .rounded(RADIUS)
            .items_center()
            .justify_center()
            .accessibility_label(Some(label.into()))
            .tooltip(tooltip(hint))
            .hover(|s| s.bg(TINT))
            .on_press(move || ui.use_result(hit, action))
            .child(glyph(icon, 16.0, MUTED))
    };
    if let Some(reason) = issue {
        row.child(
            main.accessibility_label(Some(format!("定位 {}", app.title).into()))
                .on_press(move || ui.use_result(hit, Action::Locate))
                .tooltip(tooltip(format!("{} · {reason}", app.path)))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(label.flex_1())
                                .child(group),
                        )
                        .child(
                            text(reason)
                                .text_size(px(12.0))
                                .text_color(DANGER)
                                .truncate(),
                        ),
                ),
        )
        .child(secondary(
            "编辑启动项",
            "编辑启动项 (F2)",
            icon!("pencil"),
            Action::Edit,
        ))
    } else {
        row.child(
            main.tooltip(tooltip(app.path.clone()))
                .on_press(move || ui.use_result(hit, Action::Launch))
                .child(
                    view()
                        .size(px(22.0))
                        .items_center()
                        .justify_center()
                        .child(grid::logo(ui, app, 22.0)),
                )
                .child(label.flex_1())
                .child(group),
        )
        .child(secondary(
            "定位到网格",
            "定位到网格 (Ctrl+Enter)",
            icon!("layout-grid"),
            Action::Locate,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn following_results_keeps_search_open_and_only_moves_grid_selection() {
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, size(px(320.0), px(516.0)));
        core.mount_root(&nsh_core::element::Root::of::<FollowCheck>());
        core.commit().unwrap();
    }

    #[component]
    fn FollowCheck() -> impl IntoElement {
        let ui = launcher_state(Shell::new(Ok(None)));
        ui.shell.launcher.set(true);
        let initial = ui.catalog.get_untracked();
        let hits = initial.find("Postman");
        assert_ne!(hits[0].slot.group, hits[1].slot.group);
        let current = || {
            ui.catalog
                .with_untracked(|c| c.slot(ui.focus.get_untracked()))
        };
        ui.open_search("Postman");
        for i in [0, 1, 0] {
            ui.follow_result(Some(hits[i]));
            assert_eq!(current(), hits[i].slot);
            assert!(ui.keyboard.get_untracked());
            assert!(ui.shell.launcher_search.get_untracked());
            assert_eq!(ui.query.get_untracked(), "Postman");
        }
        ui.follow_result(None);
        assert!(!ui.keyboard.get_untracked());
        ui.inspect_items();
        ui.follow_result(Some(hits[1]));
        assert_eq!(current(), hits[0].slot);
        assert_eq!(ui.catalog.get_untracked().groups, initial.groups);
        view()
    }

    #[test]
    fn locate_selects_the_original_slot_without_launching_or_moving_any_item() {
        // Element refs and animations need the executor supplied by a real
        // NSH root. No desktop window or application is launched.
        let mut core = nsh_core::Core::new(nsh_core::ApproxTextEngine, size(px(320.0), px(516.0)));
        core.mount_root(&nsh_core::element::Root::of::<LocationCheck>());
        core.commit().unwrap();
    }

    #[component]
    fn LocationCheck() -> impl IntoElement {
        let ui = launcher_state(Shell::new(Ok(None)));
        let initial = ui.catalog.get_untracked();
        let hit = initial.find("Python")[0];
        assert_ne!(initial.current, hit.slot.group);
        ui.shell.launcher.set(true);
        let cursor = point(px(25.0), px(25.0));
        ui.track_hover(cursor);
        ui.open_search("Python");
        ui.use_result(hit, result_action("ctrl+enter", false));
        ui.track_hover(cursor);
        assert!(ui.shell.launcher.get_untracked());
        assert!(!ui.shell.launcher_search.get_untracked());
        assert!(ui.keyboard.get_untracked());
        assert_eq!(ui.focus.get_untracked(), hit.slot.index);
        assert_eq!(ui.catalog.with_untracked(|c| c.current), hit.slot.group);
        assert_eq!(ui.catalog.get_untracked().groups, initial.groups);
        assert!(!ui.tab_motion.settle());
        ui.track_hover(point(px(26.0), px(25.0)));
        assert!(!ui.keyboard.get_untracked());

        // Replacing an item between painting and pressing its action must
        // leave the search open rather than selecting an unrelated target.
        ui.open_search("Python");
        ui.catalog.update(|c| {
            c.save(Some(hit.slot.index), "其他", r"C:\Tools\other.exe")
                .unwrap();
        });
        ui.use_result(hit, Action::Locate);
        assert!(ui.shell.launcher_search.get_untracked());
        view()
    }

    #[test]
    fn search_and_inspection_keep_their_default_actions() {
        assert!(matches!(result_action("enter", false), Action::Launch));
        assert!(matches!(result_action("enter", true), Action::Locate));
        for inspecting in [true, false] {
            assert!(matches!(
                result_action("ctrl+enter", inspecting),
                Action::Locate
            ));
            assert!(matches!(result_action("f2", inspecting), Action::Edit));
        }
    }

    #[test]
    fn viewport_limits_icon_requests_and_an_edited_result_cannot_resolve_to_its_replacement() {
        let mut catalog = Catalog::sample();
        let hits = catalog.find("changyong");
        assert_eq!(hits.len(), 23);
        let visible = |rows| {
            visible_hits(
                &hits,
                ViewableItems {
                    viewable: rows,
                    previous: None,
                },
            )
        };
        assert!(visible(None).is_empty());
        assert_eq!(visible(Some((4, 11))), hits[4..12]);
        assert_eq!(visible(Some((20, 30))), hits[20..]);
        assert!(visible(Some((23, 40))).is_empty());
        let hit = hits[0];
        assert!(hit.resolve(&catalog).is_some());
        catalog
            .save(Some(hit.slot.index), "新程序", r"C:\Tools\updated.exe")
            .unwrap();
        assert!(hit.resolve(&catalog).is_none());
        assert!(visible(Some((0, 0)))[0].resolve(&catalog).is_none());
    }

    #[test]
    fn arrow_keys_reveal_edge_rows_without_scrolling_the_interior() {
        let visible = Some((4, 11));
        assert_eq!(reveal_edge(0, None), Some(0.0));
        assert_eq!(reveal_edge(3, visible), Some(0.0));
        assert_eq!(reveal_edge(4, visible), Some(0.0));
        assert_eq!(reveal_edge(7, visible), None);
        assert_eq!(reveal_edge(11, visible), Some(1.0));
        assert_eq!(reveal_edge(12, visible), Some(1.0));
    }

    #[test]
    fn attached_search_respects_display_origin_and_screen_edges() {
        let area = Bounds::new(point(px(-1280.0), px(40.0)), size(px(1280.0), px(900.0)));
        let panel = |x, y| Bounds::new(point(px(x), px(y)), size(px(320.0), px(516.0)));
        let above = placement(panel(-900.0, 412.0), area, 600.0, 1.0);
        assert!(above.above);
        assert_eq!(above.rect.origin, point(px(-900.0), px(54.0)));
        let short = Bounds::new(area.origin, size(px(1280.0), px(640.0)));
        for results in [0.0, ROW, EMPTY_RESULTS, 600.0] {
            let right = placement(panel(-1110.0, 48.0), area, results, 1.0);
            assert!(!right.above);
            assert_eq!(right.rect.origin, point(px(-782.0), px(48.0)));
            let below = placement(panel(-320.0, 48.0), area, results, 1.0);
            assert!(!below.above);
            assert_eq!(below.rect.origin, point(px(-328.0), px(572.0)));
            let left = placement(panel(-320.0, 100.0), short, results, 1.0);
            assert!(!left.above);
            assert_eq!(left.rect.origin, point(px(-648.0), px(100.0)));
        }
    }

    #[test]
    fn above_panel_keeps_the_input_fixed_even_when_results_need_scrolling() {
        let area = Bounds::new(point(px(0.0), px(-800.0)), size(px(1280.0), px(800.0)));
        let panel = Bounds::new(point(px(400.0), px(-560.0)), size(px(320.0), px(516.0)));
        for scale in [1.0, 1.25, 1.5] {
            for results in [0.0, ROW, 2.0 * ROW, EMPTY_RESULTS, 4.0 * ROW, 600.0] {
                let layout = placement(panel, area, results, scale);
                assert!(layout.above);
                assert_eq!(layout.rect.left(), panel.left());
                assert_eq!(layout.rect.bottom(), panel.top() - px(GAP));
                assert!(layout.rect.top() >= area.top() + px(GAP));
                if results == 600.0 {
                    assert_eq!(layout.rect.top(), area.top() + px(GAP));
                }
            }
        }
    }
}
