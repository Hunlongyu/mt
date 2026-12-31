use super::*;
use crate::platform::windows::launcher_resize;
use model::{Catalog, Id, Item, Slot};
use nsh_core::{
    PointerEvents,
    element::input,
    keymap::{OverFocused, When},
};
use preferences::PanelPreview;
use std::{collections::HashMap, time::Instant};

mod drops;
mod editor;
mod grid;
mod icons;
mod menu;
mod model;
mod runtime;
mod search;
mod transition;

pub(super) use transition::{TabAnimation, TabMotion, TabSpeed};

pub(super) use runtime::{Data, SettingsChange};

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Tile(usize),
    Tab(Id),
}

#[derive(Clone, Copy, PartialEq)]
enum Press {
    App(Slot),
    Empty(Slot),
    Tab,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    App(Slot),
    Tab(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum HoverEffect {
    // Old launcher files and exports can still name the retired standalone effect.
    #[serde(alias = "glow")]
    Particles,
    Fill,
}

#[derive(Clone, Copy)]
struct Launcher {
    shell: Shell,
    catalog: Signal<Catalog>,
    preview_catalog: Signal<Option<Catalog>>,
    focus: Signal<usize>,
    keyboard: Signal<bool>,
    hover_effect: Memo<HoverEffect>,
    animation: Memo<(TabAnimation, TabSpeed)>,
    hovered_tile: Signal<Option<usize>>,
    #[cfg(test)]
    glows: Stored<HashMap<&'static str, AdaptiveColor>>,
    icons: icons::Icons,
    pressed: Signal<Option<Press>>,
    drag: Signal<Option<Drag>>,
    pointer: Signal<Point<Points>>,
    last_fine_wheel: Stored<Option<(Instant, isize)>>,
    pending_open: Signal<Option<runtime::Request>>,
    drop_target: Signal<Option<Target>>,
    drop_tab_timer: Stored<Option<Spawned<()>>>,
    session: Stored<u64>,
    size: Signal<Size<Points>>,
    tabs: ElementRef,
    tabs_x: Signal<f32>,
    tab_motion: TabMotion,
    menu: Signal<Option<menu::Popup>>,
    menu_focus: Signal<usize>,
    editor: Signal<Option<editor::Form>>,
    search_window: Signal<Option<desktop::WindowRef>>,
    query: Signal<String>,
    inspecting: Signal<bool>,
}

fn launcher_state(shell: Shell) -> Launcher {
    let (cols, rows) = shell.grid_shape.get_untracked();
    let (width, height) = launcher_layout::dimensions(cols, rows);
    Launcher {
        shell,
        catalog: shell.launcher_data.catalog,
        preview_catalog: signal(None),
        focus: shell.launcher_data.focus,
        keyboard: signal(false),
        hover_effect: computed(move || match shell.panel_preview.get() {
            Some(PanelPreview::Launcher { hover, .. }) => hover,
            _ => shell.hover_effect.get(),
        }),
        animation: computed(move || match shell.panel_preview.get() {
            Some(PanelPreview::Launcher {
                animation, speed, ..
            }) => (animation, speed),
            _ => (
                shell.launcher_data.tab_animation.get(),
                shell.launcher_data.tab_speed.get(),
            ),
        }),
        hovered_tile: signal(None),
        #[cfg(test)]
        glows: stored(HashMap::new()),
        icons: icons::Icons::new(),
        pressed: signal(None),
        drag: signal(None),
        pointer: signal(Point::default()),
        last_fine_wheel: stored(None),
        pending_open: signal(None),
        drop_target: signal(None),
        drop_tab_timer: stored(None),
        session: stored(0),
        size: signal(size(px(width), px(height))),
        tabs: element_ref(),
        tabs_x: signal(0.0),
        tab_motion: TabMotion::new(),
        menu: signal(None),
        menu_focus: signal(0),
        editor: signal(None),
        search_window: signal(None),
        query: signal(String::new()),
        inspecting: signal(false),
    }
}

pub(super) fn panel(shell: Shell) -> AnyElement {
    if let Some(message) = shell.launcher_data.load_error() {
        on_key("escape", move |_| shell.hide(Panel::Launcher));
        return view()
            .flex_1()
            .window_drag(true)
            .justify_center()
            .px(px(22.0))
            .gap_2()
            .child(text("无法载入启动面板").font_weight(FontWeight::SEMIBOLD))
            .child(text(message).text_color(MUTED).text_size(px(13.0)))
            .into_element();
    }
    let ui = launcher_state(shell);

    // Window layout notifications include hidden windows, DPI transitions and
    // intermediate drag sizes. Only the native end of an edge drag is an edit.
    let (sender, mut resized) = tokio::sync::mpsc::unbounded_channel();
    drop(run_on_main_thread(move || launcher_resize::listen(sender)));
    drop(spawn(async move {
        while let Some(change) = resized.recv().await {
            shell.launcher_data.resize_edges(change);
        }
    }));
    let preview_grid = computed(move || match shell.panel_preview.get() {
        Some(PanelPreview::Launcher { grid, .. }) => Some(grid),
        _ => None,
    });
    effect(move || {
        let grid = preview_grid.get();
        shell.grid_shape.get();
        ui.preview_catalog.set(grid.map(|grid| {
            let mut catalog = ui.catalog.get();
            if grid != catalog.shape() {
                catalog.resize_with_focus(grid, 0);
            }
            if let Some(group) = ui
                .preview_catalog
                .with_untracked(|old| old.as_ref().map(|c| c.current))
                && catalog.position(group).is_some()
            {
                catalog.current = group;
            }
            catalog
        }));
        ui.tab_motion.reset();
        ui.cancel_drag();
        ui.leave_drop();
        ui.hovered_tile.set(None);
        ui.menu.set(None);
    });
    let previous = stored(None);
    effect(move || {
        let animation = preview_grid.get().map(|_| ui.animation.get());
        if let (Some(old), Some(next)) = (previous.replace(animation), animation)
            && old != next
        {
            // Replay the full new effect and speed even if a prior preview is moving.
            ui.tab_motion.reset();
            untracked(|| ui.cycle(1));
        }
    });
    effect(move || {
        if !shell.launcher.get() {
            ui.tab_motion.reset();
            ui.session.replace(ui.session.get().wrapping_add(1));
            ui.leave_drop();
            ui.cancel_drag();
            ui.hovered_tile.set(None);
            ui.menu.set(None);
            ui.close_search();
            ui.close_editor();
        }
    });
    let panel = desktop::current_window();
    effect(move || {
        if panel.state().is_some_and(|s| !s.focused) {
            ui.cancel_drag();
            ui.menu.set(None);
        }
    });
    effect(move || {
        if ui.drag.get().is_some()
            || ui.menu.get().is_some()
            || shell.editing.get()
            || shell.settings.get()
        {
            ui.leave_drop();
        }
        if shell.external_drag.get() || ui.drop_target.get().is_some() || ui.menu.get().is_some() {
            ui.tab_motion.settle();
        }
        shell.launcher_menu.set(ui.menu.get().is_some());
    });
    ui.icons.bind(ui);
    ui.bind_open();
    ui.shortcuts();
    let panel = ui
        .drop_zone(grid::draggable(ui), None)
        .flex_1()
        .window_drag(true)
        .on_layout(move |rect: &Bounds<Points>| {
            if ui.size.get_untracked() != rect.size {
                ui.tab_motion.reset();
                ui.size.set(rect.size);
            }
        })
        .on_context_menu(move |e: &ContextMenuEvent| ui.show_menu(None, e))
        .child(grid::tiles(ui))
        .child(grid::tabs(ui))
        .child(grid::ghost(ui))
        .child(menu::popup(ui))
        .child(search::window(ui))
        .child(editor::window(ui));
    view()
        .flex_1()
        .child(panel)
        .child(ui.drop_hint())
        .child(shell.launcher_data.warning())
        .child(when(
            move || preview_grid.get().is_some(),
            move || grid::preview_input(ui),
        ))
        .into_element()
}

impl Launcher {
    fn displayed<R>(self, read: impl FnOnce(&Catalog) -> R) -> R {
        self.preview_catalog.with(|preview| match preview {
            Some(catalog) => read(catalog),
            None => self.catalog.with(read),
        })
    }

    fn shown(self) -> bool {
        self.shell.previewing(Panel::Launcher)
            || (self.shell.launcher.get() && !self.shell.settings.get())
    }

    fn choose(self, index: usize, keyboard: bool) {
        self.focus.set(index);
        self.keyboard.set(keyboard);
    }

    fn switch(self, group: Id, direction: Option<isize>) {
        let Some((old, delta)) = self.displayed(|c| {
            Some((
                c.current,
                c.position(group)? as isize - c.position(c.current)? as isize,
            ))
        }) else {
            return;
        };
        let preview = self.shell.previewing(Panel::Launcher);
        if delta == 0 && (!preview || direction.is_none()) {
            return;
        }
        self.pressed.set(None);
        // Keep hit tests and drop feedback aligned while dragging between categories.
        if self.drag.get_untracked().is_some()
            || self.shell.external_drag.get_untracked()
            || self.drop_target.get_untracked().is_some()
        {
            self.tab_motion.reset();
        } else {
            let (effect, speed) = self.animation.get_untracked();
            let direction = direction.unwrap_or(delta.signum());
            self.tab_motion.play(
                (old, group),
                effect,
                speed,
                direction as f32 * self.size.get_untracked().width.0,
            );
        }
        if preview {
            self.preview_catalog.update(|draft| {
                if let Some(catalog) = draft {
                    catalog.current = group;
                }
            });
        } else {
            self.shell.launcher_data.switch_category(group);
            self.choose(0, false);
        }
    }

    fn cycle(self, direction: isize) {
        self.switch(self.displayed(|c| c.neighbor(direction)), Some(direction));
    }

    fn transfer(self, from: Slot, group: Id, index: Option<usize>) {
        let mut result = None;
        self.catalog
            .update(|c| result = c.transfer(from, group, index));
        let Some((message, change)) = result else {
            return;
        };
        let Some(change) = change else {
            self.shell.notify(Panel::Launcher, message);
            return;
        };
        if self.catalog.with_untracked(|c| c.current == group) {
            self.choose(change.to.index, false);
        }
        self.shell.undo(Panel::Launcher, message, move || {
            let mut restored = None;
            self.catalog.update(|c| restored = c.undo(change));
            if let Some(index) = restored {
                self.choose(index, true);
            } else {
                self.shell.notify(Panel::Launcher, "启动项已更改，无法撤销");
            }
        });
    }

    fn shortcuts(self) {
        for key in [
            "escape",
            "tab",
            "shift+tab",
            "ctrl+f",
            "insert",
            "f2",
            "enter",
            "delete",
            "home",
            "end",
            "left",
            "right",
            "up",
            "down",
        ] {
            on_key_with(
                key,
                KeyOptions {
                    repeat: matches!(key, "left" | "right" | "up" | "down"),
                    over_focused: OverFocused::Always,
                    ..Default::default()
                },
                move |_| self.handle_key(key),
            );
        }
        on_key_char(KeyOptions::default(), move |s| {
            if !self.shell.settings.get_untracked()
                && !self.holding_item()
                && self.menu.get_untracked().is_none()
                && !s.trim().is_empty()
            {
                self.open_search(s);
            }
        });
    }

    fn handle_key(self, key: &str) {
        if self.shell.settings.get_untracked() {
            return;
        }
        if self.holding_item() {
            if key == "escape" {
                self.cancel_drag();
            }
            return;
        }
        if self.menu.get_untracked().is_some() {
            self.menu_key(key);
            return;
        }
        let index = self.focus.get_untracked();
        let item = || {
            self.catalog
                .with_untracked(|c| c.item(c.slot(index)).cloned())
        };
        let (cols, rows) = self.shell.grid_shape.get_untracked();
        let last = usize::from(cols * rows) - 1;
        let cols = usize::from(cols);
        match key {
            "escape" => {
                if self.shell.launcher_search.get_untracked() {
                    self.escape_search();
                } else {
                    self.shell.hide(Panel::Launcher);
                }
            }
            "tab" | "shift+tab" => {
                self.cycle(if key == "tab" { 1 } else { -1 });
                self.keyboard.set(true);
            }
            "ctrl+f" => self.open_search(""),
            "insert" => {
                let empty = self.catalog.with_untracked(|c| {
                    if c.item(c.slot(index)).is_none() {
                        Some(index)
                    } else {
                        c.active().free()
                    }
                });
                self.edit(editor::Form::Item(empty));
            }
            "f2" if item().is_some() => self.edit(editor::Form::Item(Some(index))),
            "delete" if item().is_some() => self.edit(editor::Form::Remove(index)),
            "enter" => {
                if let Some(app) = item() {
                    self.launch(app);
                } else if self.keyboard.get_untracked() {
                    self.edit(editor::Form::Item(Some(index)));
                }
            }
            "home" => self.choose(0, true),
            "end" => self.choose(last, true),
            "left" => self.choose(index.saturating_sub(1), true),
            "right" => self.choose((index + 1).min(last), true),
            "up" => self.choose(index.saturating_sub(cols), true),
            "down" => self.choose((index + cols).min(last), true),
            _ => {}
        }
    }
}

// A native owned window can be activated after its fields mount. Re-apply
// the initial focus once when that happens, leaving later Tab navigation intact.
fn focus_on_open(field: ElementRef) {
    let window = desktop::current_window();
    let request = window.clone();
    nsh_core::element::after_render(move || {
        request.focus();
        field.focus();
    });
    let focused = std::cell::Cell::new(false);
    effect(move || {
        if window.state().is_some_and(|s| s.focused) && !focused.replace(true) {
            nsh_core::element::after_render(move || field.focus());
        }
    });
}

fn glyph(markup: &'static str, edge: f32, color: AdaptiveColor) -> impl IntoElement {
    svg(ImageSrc::svg_markup(markup))
        .size(px(edge))
        .text_color(color)
}

fn tooltip(title: impl Into<String>) -> nsh_base::TooltipElement {
    tooltip_content(text(title.into()).text_size(px(12.0)).text_color(INK))
}

fn tooltip_content(content: impl IntoElement) -> nsh_base::TooltipElement {
    nsh_base::tooltip()
        .placement(Placement::Bottom)
        .bg(CHROME)
        .rounded(px(8.0))
        .px(px(8.0))
        .py(px(5.0))
        .shadow_md()
        .max_w(px(290.0))
        .child(content)
}
