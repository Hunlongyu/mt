//! Capture only while the user is recording in the focused editor. Text entry
//! remains available for combinations reserved by the operating system.
use super::*;
use crate::gestures::shortcut::normalize;
use nsh_core::keymap::Modifiers;

pub(super) fn control(ui: Rules) -> View {
    let target = element_ref();
    let recording = ui.recording;
    let value = ui.shortcut;
    view()
        .flex_row()
        .gap_2()
        .items_center()
        .child(
            input()
                .label("快捷键")
                .flex_1()
                .min_w(px(0.0))
                .h(px(36.0))
                .px_2()
                .rounded(RADIUS)
                .bg(SURFACE)
                .border_1()
                .border_color(LINE)
                .focus(|s| s.border_color(ACCENT))
                .max_length(64)
                .placeholder("例如 Ctrl+Shift+T")
                .value(value)
                .on_change(move |s: &str| {
                    value.set(s.to_owned());
                    ui.error.set("");
                }),
        )
        .child(
            view()
                .element_ref(&target)
                .focusable(true)
                .role(AccessibilityRole::Button)
                .label("录制手势快捷键")
                .cursor_pointer()
                .w(px(86.0))
                .h(px(36.0))
                .rounded(RADIUS)
                .bg(move || if recording.get() { TINT } else { SURFACE })
                .border_1()
                .border_color(move || if recording.get() { ACCENT } else { LINE })
                .items_center()
                .justify_center()
                .hover(|s| s.bg(HOVER))
                .focus_visible(|s| s.border_color(ACCENT))
                .on_press(move || {
                    target.focus_in_place();
                    ui.error.set("");
                    recording.update(|r| *r = !*r);
                })
                .on_blur(move || {
                    ui.cancel_recording();
                })
                .capture_keys(move || {
                    if recording.get() {
                        KeyCapture::All
                    } else {
                        KeyCapture::None
                    }
                })
                .on_key_down(move |e: &KeyEvent| {
                    if !recording.get_untracked() || e.repeat {
                        return;
                    }
                    match e.key.as_str() {
                        "Control" | "Shift" | "Alt" | "Meta" | "AltGraph" => return,
                        "Escape" => {
                            ui.cancel_recording();
                            return;
                        }
                        _ => {}
                    }
                    match chord(e.key.as_str(), e.code.as_str(), e.modifiers) {
                        Ok(key) => {
                            value.set(key);
                            ui.cancel_recording();
                        }
                        Err(message) => ui.error.set(message),
                    }
                })
                .child(
                    text(move || {
                        if recording.get() {
                            "按下快捷键"
                        } else {
                            "录制"
                        }
                    })
                    .text_size(px(13.0))
                    .text_color(ACCENT),
                ),
        )
}

fn chord(key: &str, code: &str, mods: Modifiers) -> Result<String, &'static str> {
    if mods.alt_graph {
        return Err("不支持 AltGr，请输入其他快捷键");
    }
    // Ctrl may produce a control character and Shift can turn digits into symbols.
    let main = code
        .strip_prefix("Key")
        .or_else(|| code.strip_prefix("Digit"))
        .filter(|s| s.len() == 1)
        .unwrap_or(match key {
            " " => "Space",
            "ArrowUp" => "Up",
            "ArrowDown" => "Down",
            "ArrowLeft" => "Left",
            "ArrowRight" => "Right",
            _ => key,
        });
    let mut combo = String::new();
    for (held, prefix) in [
        (mods.ctrl, "Ctrl+"),
        (mods.alt, "Alt+"),
        (mods.shift, "Shift+"),
        (mods.cmd, "Win+"),
    ] {
        if held {
            combo.push_str(prefix);
        }
    }
    combo.push_str(main);
    normalize(&combo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_physical_keys_navigation_and_unmodified_refresh() {
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Default::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(chord("\u{14}", "KeyT", ctrl_shift).unwrap(), "Ctrl+Shift+T");
        assert_eq!(chord("!", "Digit1", ctrl_shift).unwrap(), "Ctrl+Shift+1");
        assert_eq!(chord("ArrowLeft", "ArrowLeft", alt).unwrap(), "Alt+Left");
        assert_eq!(chord("F5", "F5", Modifiers::default()).unwrap(), "F5");
    }
}
