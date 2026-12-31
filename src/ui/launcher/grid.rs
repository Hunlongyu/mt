use super::*;

pub(super) mod glow;
mod particles;

const EFFECT_COLORS: [AdaptiveColor; 6] = [ACCENT, CYAN, PINK, GOLD, MINT, VIOLET];

const TAB_GAP: f32 = 4.0;
const EDGE: f32 = 8.0;
const COLUMN_GAP: f32 = 4.0;
const ROW_GAP: f32 = 8.0;
const TOP: f32 = 10.0;
const BOTTOM: f32 = 2.0;
const DRAG_THRESHOLD: f32 = 6.0;

// A constrained work area changes the space per tile, never the number of
// slots. Keep the normal icon and two-line label when there is room.
#[derive(Clone, Copy, PartialEq)]
struct TileSize {
    icon: f32,
    lines: u32,
    scale: f32,
}

impl TileSize {
    fn for_cell(width: f32, height: f32) -> Self {
        // Reserve a second line only when it fits below the full-size icon.
        let lines = if height >= 38.0 + 4.0 + 2.0 * 14.0 {
            2
        } else {
            1
        };
        let scale = (height / 34.0).min(width / 22.0).clamp(0.1, 1.0);
        let label = (4.0 + 14.0 * lines as f32) * scale;
        let icon = (height - label).min(width - 4.0).clamp(1.0, 38.0);
        Self { icon, lines, scale }
    }
}

impl Launcher {
    fn column_step(self) -> f32 {
        let cols = self.displayed(Catalog::shape).0;
        (self.size.get().width.0 - 2.0 * EDGE + COLUMN_GAP) / f32::from(cols)
    }

    fn row_metrics(self) -> (f32, f32) {
        let rows = self.displayed(Catalog::shape).1;
        let available = self.size.get().height.0 - TAB_HEIGHT - TOP - BOTTOM;
        let gap = (available / f32::from(rows) / 7.0).clamp(0.0, ROW_GAP);
        ((available + gap) / f32::from(rows) - gap, gap)
    }

    fn tab_width(self) -> f32 {
        let groups = self.displayed(|c| c.groups.len()) as f32;
        ((self.size.get().width.0 - 2.0 * EDGE + TAB_GAP) / groups - TAB_GAP).clamp(54.0, 130.0)
    }

    fn tab_left(self) -> f32 {
        let index = self.displayed(|c| c.position(c.current).unwrap_or_default());
        EDGE + (self.tab_width() + TAB_GAP) * index as f32
    }

    pub(super) fn hit(self, at: Point<Points>) -> Option<Target> {
        let (x, y) = (at.x.0, at.y.0);
        let frame = self.size.get();
        if x < 0.0 || y < 0.0 || x >= frame.width.0 || y >= frame.height.0 {
            return None;
        }
        if y >= frame.height.0 - TAB_HEIGHT {
            let width = self.tab_width();
            let offset = x - EDGE + self.tabs_x.get();
            if offset < 0.0 || offset % (width + TAB_GAP) >= width {
                return None;
            }
            let i = (offset / (width + TAB_GAP)) as usize;
            return self.displayed(|c| c.groups.get(i).map(|g| Target::Tab(g.id)));
        }
        let (cols, rows) = self.displayed(Catalog::shape);
        let cols = usize::from(cols);
        let width = self.column_step() - COLUMN_GAP;
        let (height, gap) = self.row_metrics();
        let x = x - EDGE;
        let y = y - TOP;
        if x < 0.0 || y < 0.0 || x % (width + COLUMN_GAP) >= width || y % (height + gap) >= height {
            return None;
        }
        let col = (x / (width + COLUMN_GAP)) as usize;
        let row = (y / (height + gap)) as usize;
        (col < cols && row < usize::from(rows)).then_some(Target::Tile(row * cols + col))
    }

    fn over(self, target: Target) -> bool {
        if let Some(external) = self.drop_target.get() {
            return target == external;
        }
        match (self.drag.get(), target) {
            (None, _) | (Some(Drag::Tab(_)), Target::Tile(_)) => false,
            _ => self.hit(self.pointer.get()) == Some(target),
        }
    }

    // A category switch replaces the tiles under a stationary pointer. Keep
    // the hovered cell on the panel so the new tile can use it immediately.
    pub(super) fn track_hover(self, at: Point<Points>) {
        let index = match self.hit(at) {
            Some(Target::Tile(i)) => Some(i),
            _ => None,
        };
        // NSH also sends mouse moves for modifier changes (e.g. Shift+Tab).
        // Only a real move or re-entry should take over from keyboard navigation.
        if self.pointer.get_untracked() == at && self.hovered_tile.get_untracked() == index {
            return;
        }
        if self.keyboard.get_untracked() {
            self.keyboard.set(false);
        }
        self.pointer.set(at);
        self.hovered_tile.set(index);
    }

    pub(super) fn holding_item(self) -> bool {
        self.drag.get_untracked().is_some()
            || matches!(self.pressed.get_untracked(), Some(Press::App(_)))
    }

    fn begin_drag(self, source: Drag, at: Point<Points>) {
        self.tab_motion.reset();
        self.pressed.set(None);
        self.pointer.set(at);
        self.drag.set(Some(source));
        self.last_fine_wheel.replace(None);
    }

    pub(super) fn cancel_drag(self) {
        self.pressed.set(None);
        self.drag.set(None);
        self.last_fine_wheel.replace(None);
    }

    fn activate(self, slot: Slot) {
        if let Some(app) = self.catalog.with_untracked(|c| c.item(slot).cloned()) {
            self.launch(app);
        } else {
            self.edit(editor::Form::Item(Some(slot.index)));
        }
    }

    fn release(self, at: Point<Points>) {
        let pressed = self.pressed.get_untracked();
        let drag = self.drag.get_untracked();
        self.cancel_drag();
        match (drag, self.hit(at)) {
            (None, Some(Target::Tile(i))) => {
                if let Some(Press::App(slot) | Press::Empty(slot)) = pressed
                    && slot == self.catalog.with_untracked(|c| c.slot(i))
                {
                    self.activate(slot);
                }
            }
            (Some(Drag::App(from)), Some(Target::Tile(i))) => {
                self.transfer(from, self.catalog.with_untracked(|c| c.current), Some(i));
                self.hovered_tile.set(Some(i));
            }
            (Some(Drag::App(from)), Some(Target::Tab(group))) if from.group != group => {
                self.transfer(from, group, None);
            }
            (Some(Drag::Tab(id)), Some(Target::Tab(other))) if other != id => {
                self.catalog.update(|c| c.reorder(id, other));
            }
            _ => {}
        }
    }

    fn wheel(self, e: &WheelEvent) {
        let drag = self.drag.get_untracked();
        if e.modifiers != Default::default()
            || self.menu.get_untracked().is_some()
            || self.editor.get_untracked().is_some()
            || matches!(drag, Some(Drag::Tab(_)))
            || matches!(
                self.pressed.get_untracked(),
                Some(Press::Empty(_) | Press::Tab)
            )
        {
            return;
        }
        let (dx, dy) = e.delta.xy();
        if dy.abs() <= dx.abs() {
            return;
        }
        // A wheel step can be the first movement. Pin the original slot
        // before cycle() changes the active category, even for a stationary press.
        if let Some(Press::App(slot)) = self.pressed.get_untracked() {
            self.begin_drag(Drag::App(slot), e.page_position);
        }
        let direction = dy.signum() as isize;
        let now = Instant::now();
        if e.delta.precise()
            && self.last_fine_wheel.get().is_some_and(|(last, step)| {
                step == direction && now.duration_since(last) < Duration::from_millis(115)
            })
        {
            return;
        }
        self.last_fine_wheel
            .replace(e.delta.precise().then_some((now, direction)));
        if self.drag.get_untracked().is_none() {
            self.track_hover(e.page_position);
        } else {
            self.pointer.set(e.page_position);
        }
        self.cycle(direction);
    }
}

// The settings preview supports inspection and switching categories only.
// Intercept presses above all tile controls, including empty slots.
pub(super) fn preview_input(ui: Launcher) -> View {
    view()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(0.0))
        .bottom(px(0.0))
        .window_drag(false)
        .pointer_events(PointerEvents::BoxOnly)
        .on_mouse_move(move |e: &MouseEvent| ui.track_hover(e.page_position))
        .on_mouse_leave(move |_: &MouseEvent| ui.hovered_tile.set(None))
        .on_wheel(move |e: &WheelEvent| ui.wheel(e))
        .on_press(move |e: &PressEvent| {
            if let Some(Target::Tab(id)) = ui.hit(e.page_position) {
                ui.switch(id, None);
            }
        })
}

// Handle pointer taps and drags together. A release after a category switch
// must never click the newly displayed cell, even after a cancelled drag.
pub(super) fn draggable(ui: Launcher) -> View {
    view()
        .on_mouse_move(move |e: &MouseEvent| ui.track_hover(e.page_position))
        .on_mouse_leave(move |_: &MouseEvent| ui.hovered_tile.set(None))
        .claim_touches(TouchClaim::on_start().ask(move |claim: &ClaimRequest| {
            if ui.menu.get_untracked().is_some() || ui.editor.get_untracked().is_some() {
                return;
            }
            let Some(Target::Tile(i)) = ui.hit(claim.event.page) else {
                return;
            };
            // The pointer may still be over the outgoing page. A press settles
            // the grid without launching the item moving into that position.
            if ui.tab_motion.settle() {
                ui.pressed.set(None);
                claim.claim();
                return;
            }
            let press = ui.catalog.with_untracked(|c| {
                let slot = c.slot(i);
                if c.item(slot).is_some() {
                    Press::App(slot)
                } else {
                    Press::Empty(slot)
                }
            });
            ui.choose(i, false);
            ui.pressed.set(Some(press));
            claim.claim();
        }))
        .claim_touches(TouchClaim::on_move().ask(move |claim: &ClaimRequest| {
            let gesture = claim.event.gesture;
            if gesture.delta.x.0.hypot(gesture.delta.y.0) < DRAG_THRESHOLD
                || ui.menu.get_untracked().is_some()
            {
                return;
            }
            if let Some(Target::Tab(id)) = ui.hit(gesture.origin) {
                ui.begin_drag(Drag::Tab(id), claim.event.page);
                claim.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_move(move |e: &ResponderEvent| {
            let delta = e.gesture.delta;
            if ui.drag.get_untracked().is_some() {
                ui.pointer.set(e.page);
            } else if delta.x.0.hypot(delta.y.0) >= DRAG_THRESHOLD {
                match ui.pressed.get_untracked() {
                    Some(Press::App(slot)) => ui.begin_drag(Drag::App(slot), e.page),
                    Some(Press::Empty(_)) => ui.pressed.set(None),
                    _ => {}
                }
            }
        })
        .on_responder_release(move |e: &ResponderEvent| ui.release(e.page))
        .on_responder_terminate(move |_: &ResponderEvent| ui.cancel_drag())
        .on_wheel(move |e: &WheelEvent| ui.wheel(e))
}

#[cfg(test)]
fn uses_theme_ink(mark: &str) -> bool {
    matches!(
        mark,
        "terminal" | "github-icon" | "openai-icon" | "rust" | "codex"
    )
}

pub(super) fn logo(ui: Launcher, item: &Item, edge: f32) -> AnyElement {
    #[cfg(test)]
    if let Some(logo) = item.logo {
        return sample_logo(logo, edge);
    }
    let path = item.path.to_ascii_lowercase();
    let src = if path.starts_with("http:")
        || path.starts_with("https:")
        || path.starts_with("www.")
        || path.ends_with(".url")
    {
        icon!("link")
    } else if path.ends_with(".cmd") || path.ends_with(".bat") {
        icon!("terminal")
    } else if path.ends_with(".exe") || path.ends_with(".com") {
        icon!("app-window")
    } else {
        icon!("file-text")
    };
    let source = item.icon_source();
    let icon = computed(move || ui.icons.get(&source));
    dynamic(move || match icon.get() {
        Some(icon) => image(icon.source).size(px(edge)).into_element(),
        None => glyph(src, edge, ACCENT).into_element(),
    })
}

#[cfg(test)]
fn sample_logo(logo: model::Logo, edge: f32) -> AnyElement {
    let mut size = edge;
    match logo.mark {
        "terminal" => {
            return view()
                .w(px(edge))
                .h(px(edge * 0.82))
                .bg(INK)
                .rounded(RADIUS)
                .items_center()
                .justify_center()
                .child(glyph(icon!("terminal"), edge * 0.68, SURFACE))
                .into_element();
        }
        "figma" | "obsidian-icon" | "sublimetext-icon" | "google-maps" | "git-icon"
        | "docker-icon" => size *= 1.08,
        "adobe-photoshop" | "adobe-illustrator" | "jetbrains-icon" => size *= 0.92,
        mark if uses_theme_ink(mark) => {
            // The monochrome originals have either a single explicit fill or
            // rely on SVG's default black. Make just those fills follow MT.
            let markup = logo
                .svg
                .replace("fill=\"#161614\"", "fill=\"currentColor\"")
                .replace("fill=\"#111\"", "fill=\"currentColor\"")
                .replace("<path d=", "<path fill=\"currentColor\" d=");
            return svg(ImageSrc::svg_markup(&markup))
                .size(px(edge))
                .text_color(INK)
                .into_element();
        }
        _ => {}
    }
    svg(ImageSrc::svg_markup(logo.svg))
        .size(px(size))
        .into_element()
}

#[derive(Clone, PartialEq, Eq)]
enum TileStatus {
    Running,
    Issue(String),
}

fn name_color(status: Option<&TileStatus>, highlighted: bool) -> AdaptiveColor {
    match status {
        Some(TileStatus::Running) => SUCCESS,
        _ if highlighted => ON_TINT,
        _ => INK,
    }
}

#[test]
fn running_names_stay_green_during_hover_and_keyboard_navigation() {
    let issue = TileStatus::Issue("目标不存在".into());
    for highlighted in [false, true] {
        assert_eq!(name_color(Some(&TileStatus::Running), highlighted), SUCCESS);
        let normal = if highlighted { ON_TINT } else { INK };
        assert_eq!(name_color(None, highlighted), normal);
        assert_eq!(name_color(Some(&issue), highlighted), normal);
    }
}

fn with_name(
    ui: Launcher,
    target: View,
    name: &str,
    status: Option<Memo<Option<TileStatus>>>,
    label: Text,
) -> View {
    let clipped = signal(false);
    let end = name.encode_utf16().count() as u32;
    let title = name.to_owned();
    let tip = tooltip_content(
        text(move || match status.and_then(|s| s.get()) {
            Some(TileStatus::Running) => format!("{title} · 运行中"),
            Some(TileStatus::Issue(note)) => format!("{title} · {note}"),
            None => title.clone(),
        })
        .text_size(px(12.0))
        .text_color(INK),
    );
    target
        .label(SharedString::from(name.to_owned()))
        .tooltip(tip.disabled(move || {
            (!clipped.get() && status.and_then(|s| s.get()).is_none())
                || ui.drag.get().is_some()
                || ui.menu.get().is_some()
        }))
        .child(label.on_text_layout(move |layout| {
            // DirectWrite can report the entire source range on a trimmed line.
            // Its width includes the ellipsis, but selection rectangles omit it.
            clipped.set(layout.lines().last().is_some_and(|line| {
                let visible = layout
                    .range_rects(line.start..line.end)
                    .iter()
                    .map(|r| r.size.width.0)
                    .sum::<f32>();
                line.end < end || line.width.0 > visible + 0.5
            }));
        }))
}

fn tile(
    ui: Launcher,
    slot: Slot,
    item: Option<&Item>,
    metrics: TileSize,
    previous: Memo<Option<Id>>,
) -> View {
    let edge = metrics.icon;
    let i = slot.index;
    let over = move || previous.get().is_none() && ui.over(Target::Tile(i));
    let source = move || ui.drag.get() == Some(Drag::App(slot));
    let pressed = move || ui.pressed.get() == Some(Press::App(slot));
    let active = computed(move || {
        if previous.get().is_some() {
            return false;
        }
        let target = if let Some(target) = ui.drop_target.get() {
            return target == Target::Tile(i);
        } else if ui.keyboard.get() {
            Some(ui.focus.get())
        } else {
            ui.hovered_tile.get()
        };
        target == Some(i)
            && ui.shown()
            && ui.drag.get().is_none()
            && ui.menu.get().is_none()
            && ui.editor.get().is_none()
    });
    let empty = item.is_none();
    let focused_empty = move || empty && active.get() && ui.keyboard.get();
    let highlight = move || !empty && active.get() && !pressed();
    let particles_active = move || highlight() && ui.hover_effect.get() == HoverEffect::Particles;
    let tile = view()
        .rounded(RADIUS)
        .min_w(px(0.0))
        .min_h(px(0.0))
        .px(px(2.0))
        // NSH cancels a captured pointer if its original hit view disappears.
        // The cell survives a category switch, its icon and label may not.
        .pointer_events(PointerEvents::BoxOnly)
        .window_drag(empty)
        .cursor_pointer()
        .justify_center()
        .bg(move || {
            if over() || focused_empty() || (pressed() && ui.drag.get().is_none()) {
                TINT
            } else if highlight() && ui.hover_effect.get() == HoverEffect::Fill {
                HOVER
            } else {
                SURFACE
            }
        })
        .opacity(move || if source() { 0.35_f32 } else { 1.0 })
        .on_press(move |e: &PressEvent| {
            // Pointer taps finish in release(). Preserve keyboard and assistive activation.
            if e.clicks == 0 {
                ui.activate(slot);
            }
        })
        .on_context_menu(move |e: &ContextMenuEvent| ui.show_menu(Some(Target::Tile(i)), e));
    let tile = ui.drop_zone(tile, Some(Target::Tile(i)));

    if let Some(app) = item {
        let glow = ui.glow_for(app);
        let source = app.icon_source();
        let status = computed(move || {
            ui.icons
                .issue(&source)
                .map(TileStatus::Issue)
                .or_else(|| ui.icons.is_running(&source).then_some(TileStatus::Running))
        });
        let tile = tile.child(
            view()
                .h(px(edge))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(when(particles_active, move || {
                    particles::burst(edge, ui.column_step() - COLUMN_GAP, glow.get())
                }))
                .scale(move || {
                    if pressed() && ui.drag.get().is_none() {
                        0.94_f32
                    } else {
                        1.0_f32
                    }
                })
                .transition_transform()
                .duration(|| motion(160).as_millis() as f32)
                .child(logo(ui, app, edge))
                .child(when(
                    move || matches!(status.get(), Some(TileStatus::Issue(_))),
                    move || {
                        view()
                            .absolute()
                            .pointer_events(PointerEvents::None)
                            .right(px(-2.0))
                            .bottom(px(-1.0))
                            .size(px(10.0 * metrics.scale))
                            .rounded_full()
                            .border_1()
                            .border_color(SURFACE)
                            .bg(DANGER)
                    },
                )),
        );
        with_name(
            ui,
            tile,
            &app.title,
            Some(status),
            text(app.title.clone())
                .mt(px(4.0 * metrics.scale))
                .text_size(px(12.0 * metrics.scale))
                .line_height(px(14.0 * metrics.scale))
                .text_center()
                .number_of_lines(metrics.lines)
                .text_color(move || status.with(|value| name_color(value.as_ref(), highlight())))
                .transition_colors()
                .duration(|| motion(160).as_millis() as f32),
        )
    } else {
        tile.items_center()
            .tooltip(tooltip("添加启动项").disabled(move || ui.drag.get().is_some()))
            .child(
                svg(ImageSrc::svg_markup(icon!("plus")))
                    .size(px(17.0 * metrics.scale))
                    .text_color(move || {
                        if over() || focused_empty() {
                            ACCENT
                        } else {
                            MUTED
                        }
                    })
                    .opacity(move || if active.get() || over() { 1.0_f32 } else { 0.0 })
                    .transition_opacity()
                    .duration(|| motion(160).as_millis() as f32),
            )
    }
}

pub(super) fn tiles(ui: Launcher) -> impl IntoElement {
    let metrics =
        computed(move || TileSize::for_cell(ui.column_step() - COLUMN_GAP, ui.row_metrics().0));
    let grid = move |previous: Memo<Option<Id>>| {
        // A category change updates the catalog but leaves the outgoing page
        // unchanged. Keep its image views mounted until the transition finishes.
        let page = computed(move || {
            ui.displayed(|c| c.group(previous.get().unwrap_or(c.current)).cloned())
        });
        view()
            .flex_1()
            .min_h(px(0.0))
            .grid()
            .grid_cols(move || ui.displayed(Catalog::shape).0)
            .grid_rows(move || ui.displayed(Catalog::shape).1)
            .gap_x(px(COLUMN_GAP))
            .gap_y(move || px(ui.row_metrics().1))
            .pt(px(TOP))
            .pb(px(BOTTOM))
            .px(px(EDGE))
            .child(dynamic(move || {
                let metrics = metrics.get();
                page.with(|page| {
                    let Some(page) = page else { return Vec::new() };
                    page.slots
                        .iter()
                        .enumerate()
                        .map(|(index, item)| {
                            tile(
                                ui,
                                Slot {
                                    group: page.id,
                                    index,
                                },
                                item.as_ref(),
                                metrics,
                                previous,
                            )
                        })
                        .collect::<Vec<_>>()
                })
            }))
    };
    ui.tab_motion.viewport(grid).flex_1().min_h(px(0.0))
}

#[test]
fn tiles_fit_a_temporarily_compressed_grid() {
    let normal = TileSize::for_cell(73.0, 72.0);
    assert_eq!((normal.icon, normal.lines, normal.scale), (38.0, 2, 1.0));
    let compact = TileSize::for_cell(57.0, 55.0);
    assert_eq!((compact.icon, compact.lines), (37.0, 1));
    for (width, height) in [(57.0, 55.0), (45.0, 36.0), (31.0, 27.0), (8.0, 10.0)] {
        let tile = TileSize::for_cell(width, height);
        let label = (4.0 + 14.0 * tile.lines as f32) * tile.scale;
        assert!(tile.icon + label <= height + 0.01);
        assert!(tile.icon + 4.0 <= width);
    }
}

pub(super) fn tabs(ui: Launcher) -> impl IntoElement {
    let groups = computed(move || {
        ui.displayed(|c| {
            c.groups
                .iter()
                .map(|g| (g.id, g.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let center = computed(move || ui.tab_left() + ui.tab_width() / 2.0);
    let animate = move || ui.animation.get().0 != TabAnimation::None && !reduce_motion();
    effect(move || {
        let x = center.get();
        let width = ui.size.get().width.0;
        let half = ui.tab_width() * 0.5 + EDGE;
        let scroll = ui.tabs_x.get_untracked();
        let next = scroll.min(x - half).max(x + half - width);
        if next != scroll {
            ui.tabs.scroll_to(point(px(next), px(0.0)), animate());
        }
    });
    view()
        .h(px(TAB_HEIGHT))
        .flex_shrink_0()
        .border_t_1()
        .border_color(LINE)
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .flex_1()
                .element_ref(&ui.tabs)
                .on_scroll(move |e: &ScrollEvent| ui.tabs_x.set(e.offset.x.0))
                .child(
                    view()
                        .flex_row()
                        .gap(px(TAB_GAP))
                        .px(px(EDGE))
                        .h(px(TAB_HEIGHT - 1.0))
                        .child(dynamic(move || {
                            groups
                                .get()
                                .into_iter()
                                .map(|(id, name)| {
                                    let selected = move || ui.displayed(|c| c.current == id);
                                    let hover = signal(false);
                                    let tab = view()
                                        .window_drag(false)
                                        .rounded(RADIUS)
                                        .cursor_pointer()
                                        .w(move || px(ui.tab_width()))
                                        .px(px(4.0))
                                        .justify_center()
                                        .bg(move || {
                                            if ui.over(Target::Tab(id)) {
                                                TINT
                                            } else {
                                                SURFACE
                                            }
                                        })
                                        .on_press_down(move |_: &PressEvent| {
                                            ui.pressed.set(Some(Press::Tab))
                                        })
                                        .on_press_up(move |_: &PressEvent| ui.pressed.set(None))
                                        .on_press(move |_: &PressEvent| ui.switch(id, None))
                                        .on_context_menu(move |e: &ContextMenuEvent| {
                                            ui.show_menu(Some(Target::Tab(id)), e)
                                        })
                                        .on_mouse_enter(move |_: &MouseEvent| hover.set(true))
                                        .on_mouse_leave(move |_: &MouseEvent| hover.set(false));
                                    let tab = ui.drop_zone(tab, Some(Target::Tab(id)));
                                    with_name(
                                        ui,
                                        tab,
                                        &name,
                                        None,
                                        text(name.clone())
                                            .text_size(px(13.0))
                                            .line_height(px(18.0))
                                            .text_center()
                                            .truncate()
                                            .style_when(selected, |s| {
                                                s.font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .text_color(move || {
                                                if selected() {
                                                    ACCENT
                                                } else if hover.get() {
                                                    INK
                                                } else {
                                                    MUTED
                                                }
                                            }),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }))
                        .child(indicator(
                            move || Some(center.get()),
                            move || {
                                if animate() {
                                    ui.animation.get().1.duration(205.0)
                                } else {
                                    0.0
                                }
                            },
                        )),
                ),
        )
}

pub(super) fn ghost(ui: Launcher) -> impl IntoElement {
    dynamic(move || {
        let drag = ui.drag.get()?;
        let child = ui.catalog.with(|c| match drag {
            Drag::App(slot) => c.item(slot).map(|app| logo(ui, app, 38.0)),
            Drag::Tab(id) => c
                .group(id)
                .map(|g| text(g.name.clone()).truncate().into_element()),
        })?;
        Some(
            view()
                .absolute()
                .pointer_events(PointerEvents::None)
                .left(move || ui.pointer.get().x - px(27.0))
                .top(move || ui.pointer.get().y - px(27.0))
                .size(px(54.0))
                .items_center()
                .justify_center()
                .bg(SURFACE)
                .rounded(px(8.0))
                .shadow_lg()
                .child(child),
        )
    })
}
