use super::{
    appearance::{group, identity, section, separator},
    updates::Phase,
    *,
};

pub(super) fn about(ui: Settings) -> impl IntoElement {
    let updates = ui.shell.updates;
    scrolling(
        view().gap_4().child(identity()).child(section(
            "软件更新",
            group()
                .child(setting(
                    "自动检查更新",
                    switch_control(
                        "自动检查更新",
                        move || ui.automatic.get(),
                        move |on| ui.automatic.set(on),
                    )
                    .disabled(updates.load_error.is_some()),
                ))
                .child(
                    text("启动时和每 24 小时检查一次，重启前需确认。")
                        .text_size(px(13.0))
                        .text_color(MUTED)
                        .pb_3(),
                )
                .child(separator())
                .child(
                    view()
                        .py_3()
                        .gap_2()
                        .child(text(move || updates.message.get()).text_color(move || {
                            match updates.phase.get() {
                                Phase::Failed => DANGER,
                                Phase::Ready => SUCCESS,
                                Phase::Available => ACCENT,
                                _ => INK,
                            }
                        }))
                        .child(
                            text(move || {
                                if updates.phase.get() == Phase::Ready {
                                    "确认后将退出 MT，替换程序并自动重启。"
                                } else {
                                    "优先下载差分补丁，GitHub 直连失败时自动切换镜像。"
                                }
                            })
                            .text_size(px(13.0))
                            .text_color(MUTED),
                        )
                        .child(dynamic(move || actions(ui))),
                ),
        )),
    )
}

fn actions(ui: Settings) -> View {
    let updates = ui.shell.updates;
    let row = view().flex_row().gap_2().pt_1();
    let cancel = move || footer_button("取消更新", false, || false, move || updates.cancel());
    match updates.phase.get() {
        Phase::Checking => row.child(footer_button(
            "取消检查",
            false,
            || false,
            move || updates.cancel(),
        )),
        Phase::Downloading => row.child(cancel()),
        Phase::Available => row
            .child(footer_button(
                "下载更新",
                true,
                || false,
                move || updates.download(),
            ))
            .child(footer_button(
                "重新检查",
                false,
                || false,
                move || updates.check(),
            )),
        Phase::Ready => row
            .child(footer_button(
                "重启更新",
                true,
                move || updates.installing.get(),
                move || confirm(ui),
            ))
            .child(cancel()),
        _ => row.child(footer_button(
            "检查更新",
            true,
            move || !updates.enabled(),
            move || updates.check(),
        )),
    }
}

fn confirm(ui: Settings) {
    let shell = ui.shell;
    if !shell.settings.get_untracked()
        || ui.page.get_untracked() != Page::About
        || shell.lock.active.get_untracked()
    {
        return;
    }
    if untracked(|| ui.changed() || ui.rules.editing.get() || shell.editing.get()) {
        shell.notify(Panel::Settings, "请先应用设置或完成编辑");
        return;
    }
    if untracked(|| transferring(shell) || ui.clips.pending() || shell.clips.busy.get())
        || shell.launcher_data.unsaved()
    {
        shell.notify(Panel::Settings, "请等待设置和数据保存完成");
        return;
    }
    shell.updates.install();
}

#[test]
fn preview_and_unsaved_update_draft_do_not_start_requests() {
    with_preview(|ui| {
        let updates = ui.shell.updates;
        assert!(!updates.enabled());
        assert!(ui.automatic.get_untracked());
        ui.automatic.set(false);
        assert!(untracked(|| ui.changed()));
        assert!(updates.automatic.get_untracked());
        updates.check();
        assert!(updates.phase.get_untracked() == Phase::Idle);
    });
}
