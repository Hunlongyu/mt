use super::*;
use crate::platform::windows::startup as login;

#[derive(Clone, Copy)]
pub(super) struct Draft {
    status: Signal<Option<Result<bool, &'static str>>>,
    enabled: Signal<bool>,
}

impl Draft {
    pub(super) fn new(shell: Shell) -> Self {
        let draft = Self {
            status: signal(None),
            enabled: signal(false),
        };
        if shell.in_memory() {
            draft.applied();
        } else {
            drop(spawn(async move {
                let status = blocking(login::registered)
                    .await
                    .unwrap_or(Err("无法读取开机启动设置"));
                batch(|| {
                    draft.enabled.set(status.unwrap_or(false));
                    draft.status.set(Some(status));
                });
            }));
        }
        draft
    }

    pub(super) fn changed(self) -> bool {
        matches!(self.status.get(), Some(Ok(value)) if value != self.enabled.get())
    }

    pub(super) fn applied(self) {
        self.status.set(Some(Ok(self.enabled.get_untracked())));
    }

    pub(super) async fn save(self) -> Result<(), &'static str> {
        let enabled = self.enabled.get_untracked();
        blocking(move || login::save(enabled))
            .await
            .map_err(|_| "开机启动设置保存中断")??;
        self.applied();
        Ok(())
    }

    pub(super) fn control(self) -> View {
        appearance::group()
            .child(setting(
                "开机启动",
                switch_control(
                    "开机启动",
                    move || self.enabled.get(),
                    move |v| self.enabled.set(v),
                )
                .disabled(move || !matches!(self.status.get(), Some(Ok(_)))),
            ))
            .child(
                text(move || match self.status.get() {
                    None => "正在读取当前用户的启动设置…",
                    Some(Err(error)) => error,
                    Some(Ok(true)) => "已登记，登录 Windows 时启动 MT 并驻留托盘。",
                    Some(Ok(false)) => "当前未登记，开启后将在登录 Windows 时启动 MT。",
                })
                .text_color(move || {
                    if matches!(self.status.get(), Some(Err(_))) {
                        DANGER
                    } else {
                        MUTED
                    }
                })
                .text_size(px(13.0))
                .pb_3(),
            )
    }
}

#[test]
fn registration_only_changes_on_apply_or_save() {
    with_preview(|ui| {
        assert!(!ui.changed());
        ui.startup.enabled.set(true);
        assert!(ui.changed());
        assert_eq!(ui.startup.status.get(), Some(Ok(false)));
        ui.save(AfterSave::StayOpen);
        assert!(!ui.changed());
        assert_eq!(ui.startup.status.get(), Some(Ok(true)));
        ui.startup.enabled.set(false);
        ui.close();
        assert_eq!(ui.startup.status.get(), Some(Ok(true)));
    });
}
