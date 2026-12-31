//! A fresh snapshot for each opening. Gesture rules use file names, launcher
//! entries need full paths. Neither picker keeps a process monitor running.
use super::*;
use nsh_base::{SelectElement, SelectItem, SelectValue};

pub(super) fn picker(
    width: f32,
    read: fn() -> Vec<String>,
    rows: impl Fn(Vec<String>) -> Vec<SelectItem> + Copy + 'static,
) -> SelectElement {
    let owner = Owner::current();
    let generation = stored(0_u64);
    let message = |label: &'static str| vec![SelectItem::new("", label).disabled(true)];
    let items = signal(Vec::new());
    menu_select(width)
        .items(items)
        .value(SelectValue::Controlled(None))
        .on_open(move || {
            let request = generation.get().wrapping_add(1);
            generation.replace(request);
            items.set(message("正在获取程序…"));
            owner.run(|| {
                drop(spawn(async move {
                    let result = blocking(read).await;
                    if generation.try_with(|n| *n) != Some(request) {
                        return;
                    }
                    items.set(match result {
                        Ok(paths) if paths.is_empty() => message("暂无可选程序"),
                        Ok(paths) => {
                            let choices = rows(paths);
                            if choices.is_empty() {
                                message("运行中的程序均已添加")
                            } else {
                                choices
                            }
                        }
                        Err(_) => message("无法获取程序，请重新打开列表"),
                    });
                }))
            });
        })
        .on_close(move || {
            generation.try_with(|n| *n = n.wrapping_add(1));
            items.try_set(Vec::new());
        })
}
