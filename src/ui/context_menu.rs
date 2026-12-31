//! Shared in-window context menu, including disabled entries and keyboard navigation.
use super::*;

pub(super) struct Row<T> {
    icon: &'static str,
    title: &'static str,
    shortcut: String,
    action: Option<T>,
    separator: bool,
}

impl<T> Row<T> {
    pub(super) fn new(
        icon: &'static str,
        title: &'static str,
        shortcut: impl Into<String>,
        action: T,
    ) -> Self {
        Self {
            icon,
            title,
            shortcut: shortcut.into(),
            action: Some(action),
            separator: false,
        }
    }
    pub(super) fn enabled(mut self, enabled: bool) -> Self {
        if !enabled {
            self.action = None;
        }
        self
    }
    pub(super) fn after_separator(mut self) -> Self {
        self.separator = true;
        self
    }
}

pub(super) fn key<T: Copy>(
    rows: &[Row<T>],
    focus: Signal<usize>,
    key: &str,
    dismiss: impl FnOnce(),
) -> Option<T> {
    let mut i = focus.get_untracked();
    match key {
        "escape" => dismiss(),
        "down" | "up" | "tab" | "shift+tab" => {
            let step = if matches!(key, "down" | "tab") {
                1
            } else {
                rows.len() - 1
            };
            for _ in rows {
                i = (i + step) % rows.len();
                if rows[i].action.is_some() {
                    focus.set(i);
                    break;
                }
            }
        }
        "enter" | "space" => return rows.get(i)?.action,
        _ => {}
    }
    None
}

fn menu_heights(available: f32, rows: usize, separators: usize) -> (f32, f32) {
    let fixed = 10.0 + 11.0 * separators as f32;
    // Reserve the outer margins even on the launcher's smallest 3 × 3 grid.
    let row = ((available - 16.0 - fixed) / rows.max(1) as f32)
        .floor()
        .clamp(24.0, 33.0);
    (row, fixed + row * rows as f32)
}

#[test]
fn eight_actions_fit_the_smallest_launcher_without_shrinking_normal_menus() {
    let (row, height) = menu_heights(276.0, 8, 1);
    assert!(row >= 29.0 && height + 16.0 <= 276.0);
    assert_eq!(menu_heights(276.0, 7, 1), (33.0, 252.0));
    assert_eq!(menu_heights(516.0, 8, 1), (33.0, 285.0));
}

pub(super) fn popup<T: Copy + 'static>(
    at: Point<Points>,
    size: Size<Points>,
    rows: Vec<Row<T>>,
    focus: Signal<usize>,
    run: impl Fn(T) + Copy + 'static,
    dismiss: impl Fn() + Copy + 'static,
) -> impl IntoElement {
    let width = rows
        .iter()
        .map(|row| {
            let key_width = if row.shortcut.is_empty() {
                0.0
            } else {
                23.0 + measure_text("12px Segoe UI", &row.shortcut).0
            };
            59.0 + measure_text("13px Segoe UI", row.title).0 + key_width
        })
        .fold(191.0_f32, f32::max)
        .ceil()
        .min(size.width.0 - 16.0);
    let separators = rows.iter().filter(|row| row.separator).count();
    let (row_height, height) = menu_heights(size.height.0, rows.len(), separators);
    let x = at.x.0.clamp(8.0, (size.width.0 - width - 8.0).max(8.0));
    let y = at.y.0.clamp(8.0, (size.height.0 - height - 8.0).max(8.0));
    let mut body = view()
        .absolute()
        .top(px(y))
        .left(px(x))
        .w(px(width))
        .rounded(px(8.0))
        .bg(SURFACE)
        .shadow_xl()
        .p(px(5.0))
        .bind_motion(&nsh_core::element::motion().entering(reveal()));
    for (i, row) in rows.into_iter().enumerate() {
        if row.separator {
            body = body.child(view().my(px(5.0)).mx(px(8.0)).h(px(1.0)).bg(LINE));
        }
        let mut entry = view()
            .flex_row()
            .h(px(row_height))
            .rounded(RADIUS)
            .gap(px(11.0))
            .items_center()
            .px(px(11.0))
            .child(
                svg(ImageSrc::svg_markup(row.icon))
                    .size(px(16.0))
                    .text_color(MUTED),
            )
            .child(text(row.title).flex_1().text_size(px(13.0)).truncate())
            .child(text(row.shortcut).text_size(px(12.0)).text_color(MUTED));
        if let Some(action) = row.action {
            entry = entry
                .cursor_pointer()
                .bg(move || if focus.get() == i { HOVER } else { SURFACE })
                .on_mouse_enter(move |_: &MouseEvent| focus.set(i))
                .on_press(move |_: &PressEvent| run(action));
        } else {
            entry = entry.opacity(0.48);
        }
        body = body.child(entry);
    }
    view()
        .absolute()
        .inset(px(0.0))
        .window_drag(false)
        .on_context_menu(move |_: &ContextMenuEvent| dismiss())
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .on_press(move |_: &PressEvent| dismiss()),
        )
        .child(body)
}
