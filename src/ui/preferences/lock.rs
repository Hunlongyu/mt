use super::*;
use crate::screen_lock::{
    Config as LockConfig, Display, MAX_SIZE, MAX_TEXT, MIN_SIZE, TextColor, TextStyle,
    valid_password,
};
use appearance::{group, separator};
use zeroize::Zeroizing;

mod display;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Display,
}

#[derive(Clone, Copy)]
pub(super) struct Draft {
    config: Signal<LockConfig>,
    tab: Signal<Tab>,
    size: Signal<String>,
    password: Signal<bool>,
    secret: Signal<Zeroizing<String>>,
    confirm: Signal<Zeroizing<String>>,
    pub(super) recorder: hotkey::Recorder,
    pub(super) error: Signal<String>,
}

impl Draft {
    pub(super) fn new(shell: Shell) -> Self {
        let saved = shell.lock.saved.get_untracked();
        let error = signal(String::new());
        let password = signal(saved.requires_password());
        let size = signal(saved.display.size.to_string());
        let config = signal(saved);
        // The tray may pause or resume lock while another settings page is open.
        let paused = computed(move || shell.lock.saved.with(|c| c.paused));
        let last = stored(paused.get_untracked());
        effect(move || {
            let value = paused.get();
            let before = last.replace(value);
            if value != before && config.with_untracked(|c| c.paused == before) {
                config.update(|c| c.paused = value);
            }
        });
        Self {
            config,
            tab: signal(Tab::General),
            size,
            password,
            secret: signal(Zeroizing::new(String::new())),
            confirm: signal(Zeroizing::new(String::new())),
            recorder: hotkey::Recorder::new(error),
            error,
        }
    }

    pub(super) fn changed(self, shell: Shell) -> bool {
        self.config.with(|c| {
            shell.lock.saved.with(|s| c != s)
                || c.requires_password() != self.password.get()
                || self.size.get() != c.display.size.to_string()
        }) || self.secret.with(|s| !s.is_empty())
            || self.confirm.with(|s| !s.is_empty())
    }

    pub(super) fn enable(self) -> View {
        module_enable(
            self.config,
            "启用锁屏",
            |c| c.enabled,
            |c, on| c.enabled = on,
        )
    }

    pub(super) fn page(self) -> impl IntoElement {
        view()
            .flex_1()
            .gap_3()
            .child(tab_header(
                "锁屏设置",
                self.tab,
                move |tab| {
                    self.recorder.cancel();
                    self.tab.set(tab);
                },
                [("常规", Tab::General), ("文字与样式", Tab::Display)],
            ))
            .child(dynamic(move || match self.tab.get() {
                Tab::General => self.general().into_element(),
                Tab::Display => self.display_page().into_element(),
            }))
    }

    fn general(self) -> impl IntoElement {
        scrolling(
            view()
                .gap_3()
                .child(
                    group()
                        .child(setting(
                            "锁屏快捷键",
                            self.recorder.control(
                                move || self.config.with(|c| c.hotkey.clone()),
                                move |key| self.config.update(|c| c.hotkey = key),
                            ),
                        ))
                        .child(separator())
                        .child(setting(
                            "暂停锁屏",
                            toggle(self.config, "暂停锁屏", |c| c.paused, |c, v| c.paused = v),
                        )),
                )
                .child(
                    group()
                        .child(setting(
                            "解锁方式",
                            view().w(px(242.0)).child(select_choice(
                                move || self.password.get(),
                                move |on| {
                                    self.password.set(on);
                                    self.error.set(String::new());
                                    if !on {
                                        self.secret.set(Zeroizing::new(String::new()));
                                        self.confirm.set(Zeroizing::new(String::new()));
                                    }
                                },
                                [("回车或快捷键", false), ("密码", true)],
                            )),
                        ))
                        .child(when(self.password, move || {
                            view()
                                .child(separator())
                                .child(self.password_field(
                                    "解锁密码",
                                    self.secret,
                                    move || {
                                        if self.config.with(LockConfig::requires_password) {
                                            "留空保留原密码".into()
                                        } else {
                                            "1–128 位英文字母或数字".into()
                                        }
                                    },
                                ))
                                .child(separator())
                                .child(self.password_field("确认密码", self.confirm, || {
                                    "再次输入新密码".into()
                                }))
                        })),
                )
                .child(
                    text("锁屏仅遮挡屏幕，不会锁定 Windows 账户。")
                        .text_color(MUTED)
                        .text_size(px(13.0)),
                ),
        )
    }

    fn password_field(
        self,
        label: &'static str,
        field: Signal<Zeroizing<String>>,
        prompt: impl Fn() -> String + 'static,
    ) -> View {
        setting(
            label,
            input()
                .w(px(242.0))
                .h(px(32.0))
                .px_2()
                .bg(CHROME)
                .text_color(INK)
                .rounded(RADIUS)
                .border_1()
                .border_color(LINE)
                .focus(|s| s.border_color(ACCENT))
                .label(label)
                .placeholder(prompt)
                .masked(true)
                .max_length(128)
                .value(move || field.with(|s| s.to_string()))
                .on_change(move |value: &str| {
                    field.set(Zeroizing::new(value.to_owned()));
                    self.error.set(String::new());
                }),
        )
    }

    pub(super) fn checked(self, ui: Settings, launch: &activation::Activation) -> bool {
        let mut invalid_tab = Tab::General;
        let result = (|| {
            let cfg = self.config.get_untracked();
            if self.changed(ui.shell)
                && let Some(message) = ui.shell.lock.load_error
            {
                return Err(message);
            }
            invalid_tab = Tab::Display;
            if parse_size(&self.size.get_untracked()).is_none() {
                return Err("字号应为 12 至 72 之间的整数");
            }
            cfg.display.validate()?;
            invalid_tab = Tab::General;
            cfg.validate()?;
            if let Some(message) = screen::conflict_message(&cfg, launch, &ui.clips.values()) {
                return Err(message);
            }
            if self.password.get_untracked() {
                self.secret.with_untracked(|first| {
                    self.confirm.with_untracked(|repeat| {
                        check_password(cfg.requires_password(), first, repeat)
                    })
                })?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.tab.set(invalid_tab);
        }
        self.error.set(result.err().unwrap_or("").to_owned());
        result.is_ok()
    }

    pub(super) async fn save(self, controller: screen::Controller) -> Result<(), &'static str> {
        let mut config = self.config.get_untracked();
        let password = if self.password.get_untracked() {
            self.secret
                .with_untracked(|s| (!s.is_empty()).then(|| s.clone()))
        } else {
            config.set_password(None)?;
            None
        };
        controller.save(config, password).await?;
        batch(|| {
            let saved = controller.saved.get_untracked();
            self.size.set(saved.display.size.to_string());
            self.config.set(saved);
            self.secret.set(Zeroizing::new(String::new()));
            self.confirm.set(Zeroizing::new(String::new()));
        });
        Ok(())
    }
}

fn parse_size(raw: &str) -> Option<u16> {
    raw.trim()
        .parse()
        .ok()
        .filter(|n| (MIN_SIZE..=MAX_SIZE).contains(n))
}

fn check_password(stored: bool, first: &str, repeat: &str) -> Result<(), &'static str> {
    if stored && first.is_empty() && repeat.is_empty() {
        return Ok(());
    }
    if !valid_password(first) {
        return Err("密码须为 1–128 位英文字母或数字");
    }
    if first != repeat {
        return Err("两次输入的密码不一致");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_password;

    #[test]
    fn leaving_both_fields_empty_only_keeps_an_existing_password() {
        assert!(check_password(true, "", "").is_ok());
        assert!(check_password(false, "", "").is_err());
        assert!(check_password(true, "", "x").is_err());
        assert!(check_password(true, "New1", "new1").is_err());
        assert!(check_password(false, "New1", "New1").is_ok());
        assert!(check_password(false, "ab!", "ab!").is_err());
    }
}
