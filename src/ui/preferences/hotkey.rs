use super::*;
use crate::clips::Prefs;
use nsh_core::keymap::Modifiers;

#[derive(Clone, Copy)]
pub(super) struct Recorder {
    recording: Signal<bool>,
    error: Signal<String>,
}

impl Recorder {
    pub(super) fn new(error: Signal<String>) -> Self {
        Self {
            recording: signal(false),
            error,
        }
    }

    pub(super) fn cancel(self) -> bool {
        if !self.recording.get_untracked() {
            return false;
        }
        self.recording.set(false);
        self.error.set(String::new());
        true
    }

    pub(super) fn active(self) -> bool {
        self.recording.get()
    }

    pub(super) fn control(
        self,
        current: impl Fn() -> String + 'static,
        update: impl Fn(String) + 'static,
    ) -> impl IntoElement {
        let target = element_ref();
        view()
            .element_ref(&target)
            .focusable(true)
            .role(AccessibilityRole::Button)
            .label("录制唤起快捷键")
            .h(px(32.0))
            .min_w(px(132.0))
            .px_3()
            .rounded(RADIUS)
            .border_1()
            .border_color(move || if self.recording.get() { ACCENT } else { LINE })
            .bg(CHROME)
            .items_center()
            .justify_center()
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.border_color(ACCENT))
            .on_press(move || {
                target.focus_in_place();
                self.error.set(String::new());
                self.recording.update(|v| *v = !*v);
            })
            .on_blur(move || {
                self.cancel();
            })
            .capture_keys(move || {
                if self.recording.get() {
                    KeyCapture::All
                } else {
                    KeyCapture::None
                }
            })
            .on_key_down(move |event: &KeyEvent| {
                if !self.recording.get_untracked() || event.repeat {
                    return;
                }
                match event.key.as_str() {
                    "Control" | "Alt" | "Shift" | "Meta" => return,
                    "Escape" | "Tab" => {
                        self.cancel();
                        return;
                    }
                    _ => {}
                }
                let Some(combo) =
                    shortcut(event.key.as_str(), event.code.as_str(), event.modifiers)
                else {
                    self.error
                        .set("请用 Ctrl、Alt 或 Shift 搭配字母、数字、空格或 F1–F12".into());
                    return;
                };
                if let Err(message) = Prefs::validate_hotkey(&combo) {
                    self.error.set(message);
                    return;
                }
                update(combo);
                self.cancel();
            })
            .child(text(move || {
                if self.recording.get() {
                    "按下快捷键".to_owned()
                } else {
                    current()
                }
            }))
    }
}

fn shortcut(key: &str, code: &str, mods: Modifiers) -> Option<String> {
    if mods.cmd || mods.alt_graph || !(mods.ctrl || mods.alt || mods.shift) {
        return None;
    }
    // Ctrl can produce a control character; Shift may turn digits into symbols.
    let key = if key == " " || code == "Space" {
        "Space".to_owned()
    } else if let Some(c) = code
        .strip_prefix("Digit")
        .or_else(|| code.strip_prefix("Key"))
    {
        c.to_ascii_uppercase()
    } else {
        key.to_ascii_uppercase()
    };
    if !(key == "Space"
        || (key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric())
        || key
            .strip_prefix('F')
            .and_then(|v| v.parse::<u8>().ok())
            .is_some_and(|v| (1..=12).contains(&v)))
    {
        return None;
    }
    let mut combo = String::new();
    for (held, prefix) in [
        (mods.ctrl, "Ctrl+"),
        (mods.alt, "Alt+"),
        (mods.shift, "Shift+"),
    ] {
        if held {
            combo.push_str(prefix);
        }
    }
    combo.push_str(&key);
    Some(combo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_uses_modifier_order_and_unshifted_digit() {
        let mods = Modifiers {
            alt: true,
            shift: true,
            ctrl: true,
            ..Default::default()
        };
        for (key, code, suffix) in [
            ("!", "Digit1", "1"),
            ("c", "KeyC", "C"),
            (" ", "Space", "Space"),
            ("F12", "F12", "F12"),
        ] {
            let key = shortcut(key, code, mods).unwrap();
            assert_eq!(key, format!("Ctrl+Alt+Shift+{suffix}"));
            Prefs {
                hotkey: key,
                ..Default::default()
            }
            .validate()
            .unwrap();
        }
        assert!(shortcut("c", "KeyC", Modifiers::default()).is_none());
        assert!(shortcut("F13", "F13", mods).is_none());
        assert!(
            shortcut(
                "c",
                "KeyC",
                Modifiers {
                    alt_graph: true,
                    ..mods
                }
            )
            .is_none()
        );
    }
}
