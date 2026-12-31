//! Launcher activation preferences and their app-scoped lifetime.
use super::*;
use crate::{
    clips::Prefs,
    platform::windows::{Foreground, edge},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Activation {
    pub(super) enabled: bool,
    pub(super) hotkey: String,
    pub(super) edge_enabled: bool,
    pub(super) zones: [bool; 8],
    pub(super) every_screen: bool,
    pub(super) suppress_fullscreen: bool,
    pub(super) allowlist: Vec<String>,
    pub(super) blocklist: Vec<String>,
}

impl Default for Activation {
    fn default() -> Self {
        Self {
            enabled: true,
            hotkey: hotkeys::LAUNCHER.to_owned(),
            edge_enabled: false,
            zones: [false, false, false, true, false, false, false, false],
            every_screen: false,
            suppress_fullscreen: true,
            allowlist: vec![],
            blocklist: vec![],
        }
    }
}

impl Activation {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.edge_enabled && !self.zones.contains(&true) {
            return Err("请至少选择一个屏幕边缘或角落".into());
        }
        // An imported file must respect the same limits as the settings UI.
        for list in [&self.allowlist, &self.blocklist] {
            if list.len() > 64 {
                return Err("每份程序名单最多 64 项".into());
            }
            for item in list {
                if crate::gestures::process_list(item)? != [item.trim().to_lowercase()] {
                    return Err("名单中每项应为一个程序文件名".into());
                }
            }
        }
        Prefs::validate_hotkey(&self.hotkey)
    }

    pub(super) fn conflicts(&self, clips: &Prefs) -> bool {
        self.enabled && clips.enabled && hotkeys::same_key(&self.hotkey, &clips.hotkey)
    }

    fn allows(&self, name: Option<&str>) -> bool {
        let name = name.unwrap_or_default().trim().to_lowercase();
        let listed = |list: &[String]| {
            !name.is_empty() && list.iter().any(|item| item.trim().to_lowercase() == name)
        };
        if self.allowlist.is_empty() {
            !listed(&self.blocklist)
        } else {
            listed(&self.allowlist)
        }
    }
}

pub(super) fn bind(shell: Shell) {
    effect(move || {
        let config = shell.launcher_data.activation.get();
        if !config.enabled {
            shell.launcher_search.set(false);
            shell.outside_press.set(None);
            shell.launcher.set(false);
            return;
        }
        if shell.in_memory() || !config.edge_enabled {
            return;
        }
        // NSH cancels the task on reconfiguration and shutdown. No native
        // polling is installed until the user opts in.
        drop(spawn(watch(shell, config)));
    });
}

async fn watch(shell: Shell, config: Activation) {
    let mut dwell = edge::Dwell::at_start(&config.zones, config.every_screen);
    loop {
        timer(Duration::from_millis(36)).await;
        if shell.lock.active.get_untracked()
            || shell.settings.get_untracked()
            || shell.editing.get_untracked()
            || shell.pending_caret.with(|pending| pending.is_some())
        {
            dwell.pause();
            continue;
        }
        if shell.launcher.get_untracked() {
            dwell.pause();
            continue;
        }
        let Some(anchor) = dwell.poll(&config.zones, config.every_screen) else {
            continue;
        };
        if config.suppress_fullscreen && Foreground::is_fullscreen() {
            continue;
        }
        let before = Foreground::current();
        if (!config.allowlist.is_empty() || !config.blocklist.is_empty())
            && (!config.allows(edge::foreground_process().as_deref())
                || before != Foreground::current())
        {
            continue;
        }
        batch(move || {
            shell.clipboard.set(false);
            shell.show_at(Panel::Launcher, Some(anchor));
        });
        dwell.pause();
        watch_visible(shell, before).await;
    }
}

// A missing foreground is a transient Windows hand-off. Remember MT itself
// as well, so returning to the *same* app after activating MT still dismisses.
fn left_panel<T: Copy + Eq>(
    previous: &mut Option<T>,
    now: Option<T>,
    ours: bool,
    outside_click: bool,
) -> bool {
    let changed = now.is_some_and(|next| previous.replace(next).is_some_and(|old| old != next));
    outside_click || (changed && !ours)
}

async fn watch_visible(shell: Shell, mut previous: Option<Foreground>) {
    let mut clicks = Some(edge::Clicks::new());
    while shell.launcher.get_untracked() {
        timer(Duration::from_millis(16)).await;
        if !shell.launcher.get_untracked() {
            break;
        }
        // Let settings, editors and the OLE drop grace period own their
        // interactions. Re-arm after they finish, even if MT never activated.
        if shell.settings.get_untracked()
            || shell.editing.get_untracked()
            || shell.outside_press.get_untracked().is_some()
            || shell.pending_caret.with(|pending| pending.is_some())
        {
            clicks = None;
            continue;
        }
        let current = Foreground::current();
        let Some(input) = &mut clicks else {
            clicks = Some(edge::Clicks::new());
            previous = current;
            continue;
        };
        if left_panel(
            &mut previous,
            current,
            current.is_some_and(Foreground::ours),
            input.outside(),
        ) {
            clicks = None;
            shell.dismiss_launcher();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_visit_survives_internal_focus_and_dismisses_on_return_to_caller() {
        let mut last = Some(1);
        assert!(!left_panel(&mut last, Some(1), false, false));
        assert!(!left_panel(&mut last, Some(2), true, false));
        assert!(!left_panel(&mut last, Some(3), true, false));
        assert!(!left_panel(&mut last, None, false, false));
        assert!(left_panel(&mut last, Some(1), false, false));
    }

    #[test]
    fn edge_visit_dismisses_on_same_window_click_or_switch_without_activation() {
        let mut last = Some(1);
        assert!(!left_panel(&mut last, None, false, false));
        assert!(left_panel(&mut last, Some(1), false, true));
        assert!(left_panel(&mut last, Some(2), false, false));
        assert!(left_panel(&mut last, Some(3), true, true));
    }

    #[test]
    fn defaults_keep_existing_shortcut_and_do_not_enable_polling() {
        let mut config: Activation = serde_json::from_str("{}").unwrap();
        assert_eq!(config, Activation::default());
        assert!(config.enabled && !config.edge_enabled);
        assert_eq!(config.hotkey, "Alt+Space");
        config.validate().unwrap();
        config.zones = [false; 8];
        config.validate().unwrap();
        config.edge_enabled = true;
        assert!(config.validate().is_err());
        config.zones[0] = true;
        config.hotkey = "C".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn compare_enabled_shortcuts_by_chord_and_allow_swapping() {
        let mut config = Activation {
            hotkey: "alt+c".into(),
            ..Activation::default()
        };
        let mut clips = Prefs::default();
        assert!(config.conflicts(&clips));
        config.enabled = false;
        assert!(!config.conflicts(&clips));
        config.enabled = true;
        clips.enabled = false;
        assert!(!config.conflicts(&clips));
        clips.enabled = true;
        clips.hotkey = "Alt+Space".into();
        clips.validate().unwrap();
        config.validate().unwrap();
        assert!(!config.conflicts(&clips));
    }

    #[test]
    fn allowlist_takes_priority_and_requires_a_known_process() {
        let mut config = Activation {
            blocklist: vec!["Editor.EXE".into()],
            ..Activation::default()
        };
        assert!(config.allows(None));
        assert!(!config.allows(Some("editor.exe")));
        assert!(config.allows(Some("EDITOR2.exe")));
        config.allowlist.push("editor.exe".into());
        assert!(config.allows(Some("Editor.EXE")));
        assert!(!config.allows(Some("desktop.exe")));
        assert!(!config.allows(None));
        config.validate().unwrap();
        config.allowlist.push("C:/editor.exe".into());
        assert!(config.validate().is_err());
    }
}
